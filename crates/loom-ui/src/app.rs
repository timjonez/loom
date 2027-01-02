use crate::clipboard::{PasteTarget, remote_error};
use crate::daemon;
use crate::keys::{
    Chord, KeySettings, LeaderAction, LeaderOutcome, LeaderState, render_leader_hint,
};
use crate::omarchy::{
    OmarchyStamp, OmarchyThemeInfo, current_omarchy_stamp, list_installed_omarchy_themes,
    load_active_omarchy_theme,
};
use crate::remote_term::RemoteTerminal;
use crate::theme::{Palette, ResolvedTheme, ThemeMode, ThemeSettings, configure_theme};
use crate::trackers;
use crate::views::{board, graph, modals, next, settings, sidebar, tracker};
use base64::Engine as _;
use chrono::Utc;
use eframe::egui;
use loom_client::{
    MultiServerPool, RemoteServerEntry, ServerEndpoint, ServerEvent, ServerStatus, ServersConfig,
    pair_remote, parse_pairing_uri,
};
use loom_core::control::{
    DirListParams, QuestionAnswerParams, QuestionIdParams, SessionCreateParams, SessionIdParams,
    SessionLaunchParams, SessionRestoreParams, SessionUpdateParams, SessionView,
    WorkstreamArchiveParams, WorkstreamArchiveResult, WorkstreamCreateParams, WorkstreamGetParams,
    WorkstreamLinkParams, WorkstreamTicketParams, WorkstreamUnlinkParams, WorkstreamUpdateParams,
    WorkstreamView, WorktreeInspectItem, resolve_socket_path,
};
use loom_core::dirs::{DirEntry, DirListing, join_dir, list_dirs, listing_key, match_entries, split_query};
use loom_core::history::{
    HistoryAgent, HistorySession, dirs_related, list_history, matches_query, truncate_title,
    workstream_title_for_dir,
};
use loom_core::hosts::local_host;
use loom_core::layout::GraphPositions;
use loom_core::models::{
    DEFAULT_PROFILE_ID, Host, HostKind, Profile, Question, QuestionStatus, Session, SessionStatus,
    Ticket, Workstream, WorkstreamLink, WorkstreamLinkKind, WorkstreamStatus, default_profile_id,
};
use loom_core::store::SqliteStore;
use loom_core::worktree::{
    WorktreeState, create_session_worktree, inspect_session_worktree, remove_session_worktree,
};
use loom_core::models::RemoteDevice;
use loom_harness::control::{ControlApi, ControlServerHandle, serve_control_socket};
use loom_remote::qr::QrMatrix;
use loom_remote::{PairingInfo, RemoteControlMethods, RemoteController, RemoteSettings};
use loom_harness::manager::{HarnessEvent, LiveTerminal, SessionManager};
use loom_harness::notify::{Attention, NotificationSettings};
use loom_harness::rex::link::server_socket;
use loom_harness::summary::{SUMMARY_LINES, summary_comment};
use loom_tracker::sync::DISABLED_PROVIDER;
use loom_tracker::{PluginConfig, TicketDetails, TrackerSettings, TrackerSyncService};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Persisted UI layout preferences, saved to `~/.config/loom/ui.json`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UiSettings {
    /// Preferred `[width, height]` of the workstream/session modal window.
    #[serde(default)]
    pub session_window_size: Option<[f32; 2]>,
    /// Preferred width of the sessions sidebar rail inside the workstream modal.
    #[serde(default)]
    pub session_rail_width: Option<f32>,
    /// Currently selected workspace profile id.
    #[serde(default = "default_profile_id")]
    pub active_profile_id: String,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            session_window_size: None,
            session_rail_width: None,
            active_profile_id: DEFAULT_PROFILE_ID.to_string(),
        }
    }
}

impl UiSettings {
    pub fn load(path: impl AsRef<Path>) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: impl AsRef<Path>) -> anyhow::Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Board,
    Inbox,
    Graph,
    Tracker,
    Settings,
}

/// Terminal handle rendered by `views/chats.rs`, unifying in-process local
/// terminals and remote `loomd` Protocol v2 raw byte streams.
#[derive(Clone)]
pub enum SessionTerminal {
    Local(Arc<LiveTerminal>),
    Remote(Arc<RemoteTerminal>),
}

impl SessionTerminal {
    pub fn is_attached(&self) -> bool {
        match self {
            Self::Local(t) => t.is_attached(),
            Self::Remote(t) => t.is_attached(),
        }
    }

    pub fn is_persistent(&self) -> bool {
        match self {
            Self::Local(t) => t.is_persistent(),
            Self::Remote(_) => true,
        }
    }

    pub fn has_size_override(&self) -> bool {
        match self {
            Self::Local(t) => t.backend.lock().expect("terminal backend").has_size_override(),
            Self::Remote(t) => t.is_remote_sized(),
        }
    }

    pub fn with_backend<R>(&self, f: impl FnOnce(&mut loom_term::TerminalBackend) -> R) -> R {
        match self {
            Self::Local(t) => {
                let mut backend = t.backend.lock().expect("terminal backend");
                f(&mut backend)
            }
            Self::Remote(t) => {
                let mut backend = t.backend.lock().expect("terminal backend");
                f(&mut backend)
            }
        }
    }
}

/// Snapshot of merged state fetched from all connected remote `loomd` servers.
#[derive(Default)]
pub struct RemoteSnapshot {
    pub statuses: Vec<ServerStatus>,
    pub hosts: Vec<Host>,
    pub workstreams: Vec<Workstream>,
    pub sessions: Vec<Session>,
    pub links: Vec<WorkstreamLink>,
    pub questions: Vec<Question>,
    pub tickets: Vec<Ticket>,
    pub workstream_server: HashMap<String, String>,
    pub session_server: HashMap<String, String>,
    pub question_server: HashMap<String, String>,
    pub ticket_server: HashMap<String, String>,
    pub session_program: HashMap<String, String>,
}

/// A workstream or session created on a remote `loomd`, with the state that includes it.
pub struct RemoteCreated {
    pub workstream_id: String,
    pub session_id: Option<String>,
    pub snapshot: Box<RemoteSnapshot>,
    /// Something that went wrong after the item itself was created.
    pub warning: Option<String>,
}

/// What to do on the UI thread once a remote server has carried out an action.
type RemoteThen = Box<dyn FnOnce(&mut LoomApp, serde_json::Value) + Send>;

/// The outcome of [`LoomApp::remote_action`].
pub struct RemoteDone {
    result: Result<serde_json::Value, String>,
    snapshot: RemoteSnapshot,
    then: RemoteThen,
}

/// Prefix of the host ids that stand for paired `loomd` servers. These hosts
/// live on that server, not in the local database.
const SERVER_HOST_PREFIX: &str = "server:";

fn server_host_id(server_key: &str) -> String {
    format!("{SERVER_HOST_PREFIX}{server_key}")
}

/// The server a host id stands for, or `None` for hosts in the local database.
pub fn host_server_key(host_id: &str) -> Option<&str> {
    host_id.strip_prefix(SERVER_HOST_PREFIX)
}

/// Messages from background tasks back to the UI thread.
pub enum UiEvent {
    Banner(String),
    Reload,
    RemoteSynced(Box<RemoteSnapshot>),
    ServerPaired(Result<RemoteServerEntry, String>),
    RemoteWorkstreamCreated(Result<RemoteCreated, String>),
    RemoteSessionCreated(Result<RemoteCreated, String>),
    RemoteDone(Box<RemoteDone>),
    ArchiveInspected {
        workstream_id: String,
        reports: Vec<WorktreeReport>,
    },
    TicketDetailsLoaded {
        ticket_id: String,
        result: Result<TicketDetails, String>,
    },
    DirectoryPicked {
        target: DirPickTarget,
        host_id: String,
        path: String,
    },
    DirListed {
        generation: u64,
        key: String,
        result: Result<DirListing, String>,
    },
    HistoryLoaded {
        generation: u64,
        host_id: String,
        result: Result<Vec<HistorySession>, String>,
    },
}

/// Maximum number of filtered rows rendered in the Session History modal.
pub const HISTORY_VISIBLE_LIMIT: usize = 100;

/// One rendered row in the Session History modal.
#[derive(Debug, Clone)]
pub struct HistoryRow {
    pub host_id: String,
    pub host_name: String,
    pub session: HistorySession,
    /// Matching visible session in an active workstream, if currently open in Loom.
    pub open_session_id: Option<String>,
    /// Whether this session matches an archived session or archived workstream in Loom.
    pub archived_in_loom: bool,
    /// Name of the matching Loom workstream, if any.
    pub workstream_title: Option<String>,
}

/// State for the cross-host Session History modal (Claude Code, OpenCode, Antigravity).
#[derive(Default)]
pub struct SessionHistoryState {
    pub open: bool,
    pub query: String,
    /// `None` = all hosts, `Some(host_id)` = single host.
    pub host_filter: Option<String>,
    /// `None` = all harnesses, `Some(agent)` = single harness.
    pub agent_filter: Option<HistoryAgent>,
    /// When true, only sessions previously archived in Loom are shown.
    pub archived_only: bool,
    pub selected: usize,
    pub focus_search: bool,
    /// Cached per-host history listings, retained across opens so the list renders immediately.
    pub entries_by_host: HashMap<String, Vec<HistorySession>>,
    /// Hosts currently being queried in the background.
    pub loading_hosts: HashSet<String>,
    /// Most recent error message per host.
    pub failed_hosts: HashMap<String, String>,
    /// Tracks `(host_id, agent, external_id) -> loom session_id` for sessions opened via history.
    pub reopened_sessions: HashMap<(String, HistoryAgent, String), String>,
    /// Bumped on every refresh; responses from earlier refreshes are ignored.
    pub generation: u64,
}

/// Which form a folder-picker result should be written into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DirPickTarget {
    #[default]
    NewWorkstream,
    EditWorkstream,
    AddSession,
}

/// In-app directory browser for hosts the native picker can't see (SSH).
/// Driven by one typed path: the part up to the last `/` is listed and the
/// rest filters that listing, like shell tab completion.
#[derive(Default)]
pub struct DirBrowser {
    pub open: bool,
    pub target: DirPickTarget,
    pub host_id: String,
    pub query: String,
    /// Listings fetched while this browser is open, by `listing_key`.
    pub listings: HashMap<String, Result<DirListing, String>>,
    pub pending: HashSet<String>,
    /// Index into the current matches.
    pub highlight: usize,
    pub show_hidden: bool,
    /// Directories already used on this host, most recent first.
    pub recent: Vec<String>,
    /// Set when the query changes programmatically, so the input moves its
    /// cursor to the end.
    pub cursor_to_end: bool,
    /// Bumped on every open; responses from earlier opens are dropped.
    pub generation: u64,
}

impl DirBrowser {
    fn base_key(&self) -> String {
        listing_key(split_query(&self.query).0)
    }

    pub fn partial(&self) -> &str {
        split_query(&self.query).1
    }

    /// The listing for the typed directory, once it has arrived.
    pub fn current(&self) -> Option<&Result<DirListing, String>> {
        self.listings.get(&self.base_key())
    }

    pub fn matches(&self) -> Vec<&DirEntry> {
        match self.current() {
            Some(Ok(l)) => match_entries(&l.dirs, self.partial(), self.show_hidden),
            _ => Vec::new(),
        }
    }

    pub fn highlighted(&self) -> Option<&DirEntry> {
        let m = self.matches();
        m.get(self.highlight.min(m.len().saturating_sub(1))).copied()
    }

    /// What "Select" would pick: the typed directory itself when nothing is
    /// being filtered, otherwise the highlighted match.
    pub fn selection(&self) -> Option<String> {
        let Some(Ok(l)) = self.current() else { return None };
        if self.partial().is_empty() {
            return Some(l.path.clone());
        }
        self.highlighted().map(|d| join_dir(&l.path, &d.name))
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.highlight = 0;
        self.cursor_to_end = true;
    }

    /// Completes the query to a child of the typed directory and lists it.
    pub fn descend(&mut self, name: &str) {
        let base = split_query(&self.query).0.to_string();
        let base = if base.is_empty() { "~/".to_string() } else { base };
        self.set_query(format!("{base}{name}/"));
    }

    pub fn move_highlight(&mut self, delta: isize) {
        let n = self.matches().len();
        if n > 0 {
            self.highlight = (self.highlight.min(n - 1) as isize + delta).rem_euclid(n as isize) as usize;
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorktreeReport {
    pub session_id: String,
    pub session_title: String,
    pub host: Host,
    pub repo_cwd: String,
    pub state: Result<WorktreeState, String>,
}

impl WorktreeReport {
    pub fn is_safe(&self) -> bool {
        self.state.as_ref().is_ok_and(WorktreeState::is_safe_to_remove)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketWorkstreamFilter {
    All,
    HasWorkstream,
    NoWorkstream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardFilter {
    All,
    Ticketed,
    OneOff,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphSelection {
    None,
    Workstream(String),
    Session(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphNodeDrag {
    Workstream(String),
    Session(String),
}

#[derive(Default)]
pub struct NewWorkstreamForm {
    pub open: bool,
    pub ticket_query: String,
    pub ticket_id: Option<String>,
    pub title: String,
    pub host_id: String,
    pub cwd: String,
    pub details: String,
    /// Waiting for a remote server to create it.
    pub creating: bool,
}

#[derive(Default)]
pub struct EditWorkstreamForm {
    pub open: bool,
    pub workstream_id: String,
    pub title: String,
    pub host_id: String,
    pub cwd: String,
    pub details: String,
    pub profile_id: String,
    pub muted: bool,
}

#[derive(Default)]
pub struct RenameSessionForm {
    pub open: bool,
    pub session_id: String,
    pub title: String,
}

pub struct AddSessionForm {
    pub open: bool,
    pub workstream_id: String,
    pub title: String,
    pub host_id: String,
    pub cwd: String,
    pub use_worktree: bool,
    /// The (host, cwd) last probed for a `.git` dir, so the worktree default
    /// is only recomputed when the location changes.
    pub worktree_probe: Option<(String, String)>,
    /// Waiting for a remote server to create it.
    pub creating: bool,
}

impl Default for AddSessionForm {
    fn default() -> Self {
        Self {
            open: false,
            workstream_id: String::new(),
            title: String::new(),
            host_id: "local".into(),
            cwd: String::new(),
            use_worktree: false,
            worktree_probe: None,
            creating: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkChoice {
    Related,
    Blocks,
    BlockedBy,
}

pub struct LinkWorkstreamForm {
    pub open: bool,
    pub workstream_id: String,
    pub target_id: Option<String>,
    pub kind: LinkChoice,
}

impl Default for LinkWorkstreamForm {
    fn default() -> Self {
        Self {
            open: false,
            workstream_id: String::new(),
            target_id: None,
            kind: LinkChoice::Related,
        }
    }
}

#[derive(Default)]
pub struct AttachTicketForm {
    pub open: bool,
    pub workstream_id: String,
    pub query: String,
}

#[derive(Default)]
pub struct ArchiveForm {
    pub workstream_id: Option<String>,
    pub inspecting: bool,
    pub reports: Vec<WorktreeReport>,
    pub remove_worktrees: bool,
    pub force: bool,
}

#[derive(Default)]
pub struct AddHostForm {
    pub open: bool,
    pub focus_name: bool,
    pub name: String,
    pub uri: String,
    pub repo_root: String,
    pub error: Option<String>,
}

/// Settings → Remote Control inputs and what it's showing.
#[derive(Default)]
pub struct RemoteForm {
    /// Empty for automatic.
    pub bind_input: String,
    pub port_input: String,
    pub devices: Vec<RemoteDevice>,
    pub pairing: Option<(PairingInfo, QrMatrix)>,
    pub pending_revoke_id: Option<String>,
    pub error: Option<String>,
}

impl RemoteForm {
    fn from_settings(s: &RemoteSettings) -> Self {
        Self {
            bind_input: s.bind_address.clone().unwrap_or_default(),
            port_input: s.port.to_string(),
            ..Self::default()
        }
    }
}

#[derive(Default, Clone)]
pub struct QuestionDraft {
    pub selected_ids: Vec<String>,
    pub custom_text: String,
    pub error: Option<String>,
}

pub struct LoomApp {
    pub tab: Tab,
    pub store: SqliteStore,
    pub manager: Arc<SessionManager>,
    pub runtime: Arc<tokio::runtime::Runtime>,
    pub event_rx: mpsc::UnboundedReceiver<(String, HarnessEvent)>,
    pub ui_tx: mpsc::Sender<UiEvent>,
    pub ui_rx: mpsc::Receiver<UiEvent>,
    pub hosts: Vec<Host>,
    pub profiles: Vec<Profile>,
    pub active_profile_id: String,
    /// Active workstream counts keyed by profile id (across local + paired servers).
    pub profile_workstream_counts: HashMap<String, usize>,
    pub new_profile_name: String,
    pub profile_error: Option<String>,
    pub editing_profile_id: Option<String>,
    pub editing_profile_name: String,
    pub pending_delete_profile_id: Option<String>,
    pub rex_status: Arc<Mutex<HashMap<String, bool>>>,
    pub tickets: Vec<Ticket>,
    pub workstreams: Vec<Workstream>,
    pub workstream_links: Vec<WorkstreamLink>,
    pub sessions: Vec<Session>,
    pub pending_questions: Vec<Question>,
    pub question_drafts: HashMap<String, QuestionDraft>,
    /// Questions the user hid in the session pane to read the terminal; still pending.
    pub collapsed_questions: HashSet<String>,
    pub open_workstream_id: Option<String>,
    pub selected_session_id: Option<String>,
    /// Sessions that finished working while off screen, until the user opens them.
    pub unseen_idle: HashSet<String>,
    pub graph_selection: GraphSelection,
    pub graph_link_drag: Option<String>,
    pub graph_node_drag: Option<GraphNodeDrag>,
    /// Unsnapped hub offset of the session being dragged.
    pub graph_drag_raw: Option<[f32; 2]>,
    pub graph_positions: GraphPositions,
    /// Cleared to make the graph fit itself to the viewport on next render.
    pub graph_fitted: bool,
    pub tracker_cfg_path: PathBuf,
    pub graph_pan: egui::Vec2,
    pub graph_zoom: f32,
    /// Set to give the selected session's terminal keyboard focus.
    pub focus_terminal: bool,
    /// Set during rendering when a session terminal holds keyboard focus.
    pub terminal_focused: bool,
    /// Whether the selected session's terminal fills the whole window.
    pub session_fullscreen: bool,
    pub status_banner: Option<String>,
    pub new_workstream: NewWorkstreamForm,
    pub edit_workstream: EditWorkstreamForm,
    /// A workstream awaiting confirmation before it's deleted.
    pub pending_delete_workstream_id: Option<String>,
    pub rename_session: RenameSessionForm,
    pub add_session: AddSessionForm,
    pub dir_browser: DirBrowser,
    pub session_history: SessionHistoryState,
    pub link_form: LinkWorkstreamForm,
    pub attach_form: AttachTicketForm,
    pub archive_form: ArchiveForm,
    pub add_host: AddHostForm,
    pub pending_remove_host_id: Option<String>,
    /// Id of the tracker plugin selected in Settings; `None` disables syncing.
    pub active_tracker: Option<String>,
    /// Settings inputs for each tracker plugin, keyed by plugin id.
    pub tracker_inputs: BTreeMap<String, PluginConfig>,
    pub sync_interval_input: String,
    pub pending_delete_session_id: Option<String>,
    /// A running session awaiting confirmation before it's stopped and archived.
    pub pending_archive_session_id: Option<String>,
    /// Whether the workstream rail lists archived sessions below the visible ones.
    pub show_archived_sessions: bool,
    pub board_search: String,
    pub board_filter: BoardFilter,
    pub board_host_filter: Option<String>,
    pub board_needs_you_only: bool,
    pub board_show_archived: bool,
    pub tracker_search: String,
    pub tracker_project_filter: Option<String>,
    pub tracker_status_filter: Option<String>,
    pub tracker_priority_filter: Option<String>,
    pub tracker_assignee_filter: Option<String>,
    pub tracker_label_filter: Option<String>,
    pub tracker_open_only: bool,
    pub tracker_workstream_filter: TicketWorkstreamFilter,
    pub tracker_visible_limit: usize,
    pub selected_ticket_id: Option<String>,
    pub ticket_details_cache: HashMap<String, TicketDetails>,
    pub ticket_details_loading: Option<String>,
    pub ticket_details_error: Option<(String, String)>,
    pub notify_cfg_path: Option<PathBuf>,
    pub notification_settings: NotificationSettings,
    /// Session ids of desktop notifications the user clicked.
    notification_clicks: Option<mpsc::UnboundedReceiver<String>>,
    pub key_cfg_path: Option<PathBuf>,
    pub key_settings: KeySettings,
    pub leader: LeaderState,
    pub ui_cfg_path: Option<PathBuf>,
    pub ui_settings: UiSettings,
    pub theme_cfg_path: Option<PathBuf>,
    pub theme_settings: ThemeSettings,
    pub theme: ResolvedTheme,
    pub omarchy_themes: Vec<OmarchyThemeInfo>,
    /// Cached `(display_name, is_light)` of the live system Omarchy theme, if detected.
    pub system_omarchy_theme: Option<(String, bool)>,
    omarchy_stamp: Option<OmarchyStamp>,
    omarchy_last_poll: Instant,
    control_server: Option<ControlServerHandle>,
    /// Remote Control for the Android app; `None` until the control API starts.
    pub remote: Option<Arc<RemoteController>>,
    pub remote_form: RemoteForm,
    /// Multi-server client pool connecting to remote `loomd` instances.
    pub pool: Arc<MultiServerPool>,
    pub servers_cfg: ServersConfig,
    servers_cfg_path: Option<PathBuf>,
    pub server_statuses: Vec<ServerStatus>,
    pub add_server_uri: String,
    pub add_server_busy: bool,
    pub add_server_error: Option<String>,
    pub pending_remove_server_id: Option<String>,
    remote_hosts: Vec<Host>,
    remote_workstreams: Vec<Workstream>,
    remote_sessions: Vec<Session>,
    remote_links: Vec<WorkstreamLink>,
    remote_questions: Vec<Question>,
    seen_remote_question_ids: HashSet<String>,
    seeded_remote_servers: HashSet<String>,
    remote_tickets: Vec<Ticket>,
    workstream_server: HashMap<String, String>,
    session_server: HashMap<String, String>,
    question_server: HashMap<String, String>,
    ticket_server: HashMap<String, String>,
    remote_session_program: HashMap<String, String>,
    remote_terminals: Arc<Mutex<HashMap<(String, String), Arc<RemoteTerminal>>>>,
    egui_ctx: egui::Context,
    theme_dirty: bool,
    #[cfg(test)]
    skip_launch: bool,
    #[cfg(test)]
    skip_history_fetch: bool,
    #[cfg(test)]
    last_launched_argv: Option<Vec<String>>,
    #[cfg(test)]
    remote_question_dings: usize,
}

impl LoomApp {
    pub fn new(ctx: egui::Context) -> Self {
        let db_path = dirs_db_path();
        let store = match SqliteStore::open_path(&db_path) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!("failed to open {}: {e:#}; using in-memory store", db_path.display());
                SqliteStore::open_in_memory().expect("in-memory store")
            }
        };
        let mut app = Self::with_store(store, ctx.clone());
        app.theme_cfg_path = Some(dirs_theme_cfg_path());
        app.load_theme_settings();
        app.notify_cfg_path = Some(dirs_notify_cfg_path());
        app.load_notification_settings();
        app.key_cfg_path = Some(dirs_key_cfg_path());
        app.load_key_settings();
        app.ui_cfg_path = Some(dirs_ui_cfg_path());
        app.load_ui_settings();
        let servers_path = ServersConfig::default_path();
        app.servers_cfg = ServersConfig::load(&servers_path);
        app.servers_cfg_path = Some(servers_path);
        let _ = app.store.expire_all_pending_questions(Utc::now().timestamp());
        app.reload();
        let sock_path = resolve_socket_path();
        if !daemon::is_daemon_running(&sock_path) {
            match daemon::ensure_local_daemon(&sock_path) {
                Ok(()) => {
                    tracing::info!("auto-started local loomd on {}", sock_path.display());
                }
                Err(e) => {
                    tracing::debug!("loomd auto-start unavailable ({e:#}); serving control socket in-process");
                    app.start_control_server(ctx);
                }
            }
        } else {
            tracing::info!("external loomd detected on {}", sock_path.display());
        }
        app.start_remote_pool();
        app.start_background_sync();
        app.reattach_running_sessions();
        app
    }

    fn start_control_server(&mut self, ctx: egui::Context) {
        let path = resolve_socket_path();
        let ui_tx = self.ui_tx.clone();
        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = ui_tx.try_send(UiEvent::Reload);
            ctx.request_repaint();
        });
        let _guard = self.runtime.enter();
        let api = ControlApi::new(path.clone(), self.manager.clone(), on_change.clone());
        let remote = RemoteController::new(
            api.clone(),
            self.runtime.handle().clone(),
            &dirs_config_dir(),
            on_change,
        );
        api.set_extension(Some(Arc::new(RemoteControlMethods(remote.clone()))));
        self.remote_form = RemoteForm::from_settings(&remote.settings());
        self.remote = Some(remote);
        self.reload_remote_devices();
        match serve_control_socket(api) {
            Ok(handle) => {
                tracing::info!("control socket listening at {}", handle.path().display());
                self.control_server = Some(handle);
            }
            Err(e) => {
                tracing::warn!(
                    "couldn't start control socket at {}: {e:#}",
                    path.display()
                );
            }
        }
    }

    pub fn with_store(store: SqliteStore, ctx: egui::Context) -> Self {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime"),
        );
        // Keys belong to the session; egui's Ctrl+Plus/Minus/0 zoom would take them.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let repaint_ctx = ctx.clone();
        let on_repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            repaint_ctx.request_repaint();
        });
        let focus_ctx = ctx.clone();
        let on_focus: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            focus_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            focus_ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        });
        let (manager, event_rx) = SessionManager::new(store.clone(), on_repaint, on_focus);
        let notification_clicks = manager.take_notification_clicks();
        let manager = Arc::new(manager);
        let (ui_tx, ui_rx) = mpsc::channel(64);

        let _ = store.upsert_host(&local_host());
        let hosts = store.list_hosts().unwrap_or_else(|_| vec![local_host()]);
        let profiles = store.list_profiles().unwrap_or_default();

        let cfg_path = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".config/loom/trackers.json"))
            .unwrap_or_else(|| PathBuf::from("/tmp/loom-trackers.json"));
        let tracker_cfg = TrackerSettings::load(&cfg_path, trackers::registry());
        let default_tracker_cfg = tracker_cfg.for_profile(DEFAULT_PROFILE_ID);

        let mut app = Self {
            tab: Tab::Board,
            store,
            manager,
            runtime,
            event_rx,
            ui_tx,
            ui_rx,
            hosts,
            profiles,
            active_profile_id: DEFAULT_PROFILE_ID.to_string(),
            profile_workstream_counts: HashMap::new(),
            new_profile_name: String::new(),
            profile_error: None,
            editing_profile_id: None,
            editing_profile_name: String::new(),
            pending_delete_profile_id: None,
            rex_status: Arc::new(Mutex::new(HashMap::new())),
            tickets: Vec::new(),
            workstreams: Vec::new(),
            workstream_links: Vec::new(),
            sessions: Vec::new(),
            pending_questions: Vec::new(),
            question_drafts: HashMap::new(),
            collapsed_questions: HashSet::new(),
            open_workstream_id: None,
            selected_session_id: None,
            unseen_idle: HashSet::new(),
            graph_selection: GraphSelection::None,
            graph_link_drag: None,
            graph_node_drag: None,
            graph_drag_raw: None,
            graph_positions: GraphPositions::default(),
            graph_fitted: false,
            tracker_cfg_path: cfg_path,
            graph_pan: egui::Vec2::new(40.0, 32.0),
            graph_zoom: 0.8,
            focus_terminal: false,
            terminal_focused: false,
            session_fullscreen: false,
            status_banner: None,
            new_workstream: NewWorkstreamForm::default(),
            edit_workstream: EditWorkstreamForm::default(),
            pending_delete_workstream_id: None,
            rename_session: RenameSessionForm::default(),
            add_session: AddSessionForm::default(),
            dir_browser: DirBrowser::default(),
            session_history: SessionHistoryState::default(),
            link_form: LinkWorkstreamForm::default(),
            attach_form: AttachTicketForm::default(),
            archive_form: ArchiveForm::default(),
            add_host: AddHostForm::default(),
            pending_remove_host_id: None,
            active_tracker: default_tracker_cfg
                .resolved_provider(trackers::registry())
                .map(|p| p.id().to_string()),
            tracker_inputs: default_tracker_cfg.plugins.clone(),
            sync_interval_input: default_tracker_cfg
                .sync_interval_minutes
                .map(|m| m.to_string())
                .unwrap_or_default(),
            pending_delete_session_id: None,
            pending_archive_session_id: None,
            show_archived_sessions: false,
            board_search: String::new(),
            board_filter: BoardFilter::All,
            board_host_filter: None,
            board_needs_you_only: false,
            board_show_archived: false,
            tracker_search: String::new(),
            tracker_project_filter: None,
            tracker_status_filter: None,
            tracker_priority_filter: None,
            tracker_assignee_filter: None,
            tracker_label_filter: None,
            tracker_open_only: false,
            tracker_workstream_filter: TicketWorkstreamFilter::All,
            tracker_visible_limit: 100,
            selected_ticket_id: None,
            ticket_details_cache: HashMap::new(),
            ticket_details_loading: None,
            ticket_details_error: None,
            notify_cfg_path: None,
            notification_settings: NotificationSettings::default(),
            notification_clicks,
            key_cfg_path: None,
            key_settings: KeySettings::default(),
            leader: LeaderState::default(),
            ui_cfg_path: None,
            ui_settings: UiSettings::default(),
            theme_cfg_path: None,
            theme_settings: ThemeSettings::default(),
            theme: ResolvedTheme::dark(),
            omarchy_themes: Vec::new(),
            system_omarchy_theme: None,
            omarchy_stamp: None,
            omarchy_last_poll: Instant::now(),
            control_server: None,
            remote: None,
            remote_form: RemoteForm::default(),
            pool: Arc::new(MultiServerPool::new()),
            servers_cfg: ServersConfig::default(),
            servers_cfg_path: None,
            server_statuses: Vec::new(),
            add_server_uri: String::new(),
            add_server_busy: false,
            add_server_error: None,
            pending_remove_server_id: None,
            remote_hosts: Vec::new(),
            remote_workstreams: Vec::new(),
            remote_sessions: Vec::new(),
            remote_links: Vec::new(),
            remote_questions: Vec::new(),
            seen_remote_question_ids: HashSet::new(),
            seeded_remote_servers: HashSet::new(),
            remote_tickets: Vec::new(),
            workstream_server: HashMap::new(),
            session_server: HashMap::new(),
            question_server: HashMap::new(),
            ticket_server: HashMap::new(),
            remote_session_program: HashMap::new(),
            remote_terminals: Arc::new(Mutex::new(HashMap::new())),
            egui_ctx: ctx,
            theme_dirty: true,
            #[cfg(test)]
            skip_launch: false,
            #[cfg(test)]
            skip_history_fetch: false,
            #[cfg(test)]
            last_launched_argv: None,
            #[cfg(test)]
            remote_question_dings: 0,
        };
        app.reload();
        app
    }

    // ---- theming ----

    pub fn palette(&self) -> Palette {
        self.theme.palette.clone()
    }

    pub fn terminal_theme(&self) -> loom_term::TerminalTheme {
        self.theme.terminal.clone()
    }

    pub fn omarchy_available(&self) -> bool {
        self.system_omarchy_theme.is_some() || !self.omarchy_themes.is_empty()
    }

    pub fn active_theme_mode(&self) -> ThemeMode {
        self.theme_settings
            .resolved_mode(self.system_omarchy_theme.is_some())
    }

    fn refresh_system_omarchy_cache(&mut self) {
        self.omarchy_stamp = current_omarchy_stamp();
        self.system_omarchy_theme =
            load_active_omarchy_theme().map(|t| (t.display_name, t.colors.is_light));
    }

    /// Loads saved theme settings from disk (if configured), discovers installed
    /// Omarchy themes, and resolves the initial palette.
    pub fn load_theme_settings(&mut self) {
        if let Some(path) = &self.theme_cfg_path {
            self.theme_settings = ThemeSettings::load(path);
        }
        self.omarchy_themes = list_installed_omarchy_themes();
        self.refresh_system_omarchy_cache();
        self.omarchy_last_poll = Instant::now();
        self.theme = ResolvedTheme::resolve(&self.theme_settings);
        // Set now, not on the first frame: restored sessions may query their
        // terminal's colors before anything is drawn.
        loom_term::set_query_theme(self.theme.terminal.clone());
        self.theme_dirty = true;
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.theme_settings.mode = Some(mode);
        if mode == ThemeMode::Omarchy && self.omarchy_themes.is_empty() {
            self.omarchy_themes = list_installed_omarchy_themes();
        }
        self.apply_and_save_theme();
    }

    pub fn set_omarchy_theme_override(&mut self, slug: Option<String>) {
        self.theme_settings.mode = Some(ThemeMode::Omarchy);
        self.theme_settings.omarchy_theme = slug;
        self.apply_and_save_theme();
    }

    /// Cycles through Omarchy (when available) -> Dark -> Light for quick switching.
    pub fn cycle_theme_mode(&mut self) {
        let next = match self.active_theme_mode() {
            ThemeMode::Omarchy => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => {
                if self.omarchy_available() {
                    ThemeMode::Omarchy
                } else {
                    ThemeMode::Dark
                }
            }
        };
        self.set_theme_mode(next);
    }

    pub fn refresh_omarchy_theme(&mut self) {
        self.omarchy_themes = list_installed_omarchy_themes();
        self.refresh_system_omarchy_cache();
        self.omarchy_last_poll = Instant::now();
        self.theme = ResolvedTheme::resolve(&self.theme_settings);
        self.theme_dirty = true;
    }

    fn apply_and_save_theme(&mut self) {
        self.refresh_system_omarchy_cache();
        self.omarchy_last_poll = Instant::now();
        self.theme = ResolvedTheme::resolve(&self.theme_settings);
        self.theme_dirty = true;
        if let Some(path) = &self.theme_cfg_path
            && let Err(e) = self.theme_settings.save(path)
        {
            tracing::warn!("failed to save theme settings to {}: {e:#}", path.display());
            self.status_banner = Some(format!("Failed to save theme settings: {e:#}"));
        }
    }

    /// Polls for live Omarchy desktop theme changes (~1 Hz) when following the
    /// system Omarchy theme.
    fn poll_omarchy_theme(&mut self) {
        if self.active_theme_mode() != ThemeMode::Omarchy
            || self.theme_settings.omarchy_theme.is_some()
        {
            return;
        }
        if self.omarchy_last_poll.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.omarchy_last_poll = Instant::now();
        let stamp = current_omarchy_stamp();
        if stamp != self.omarchy_stamp {
            self.refresh_system_omarchy_cache();
            self.theme = ResolvedTheme::resolve(&self.theme_settings);
            self.theme_dirty = true;
        }
    }

    // ---- keyboard ----

    pub fn load_key_settings(&mut self) {
        if let Some(path) = &self.key_cfg_path {
            self.key_settings = KeySettings::load(path);
        }
    }

    // ---- ui layout ----

    pub fn load_ui_settings(&mut self) {
        if let Some(path) = &self.ui_cfg_path {
            self.ui_settings = UiSettings::load(path);
        }
        let saved_profile = self.ui_settings.active_profile_id.clone();
        if !saved_profile.is_empty() && self.profiles.iter().any(|p| p.id == saved_profile) {
            self.active_profile_id = saved_profile;
        } else {
            self.active_profile_id = DEFAULT_PROFILE_ID.to_string();
        }
        self.load_tracker_inputs_for_active_profile();
    }

    // ---- profiles ----

    pub fn active_profile(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == self.active_profile_id)
    }

    pub fn active_profile_name(&self) -> &str {
        self.active_profile()
            .map(|p| p.name.as_str())
            .unwrap_or("Default")
    }

    pub fn profile_name(&self, id: &str) -> String {
        self.profiles
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Default".to_string())
    }

    pub fn load_tracker_inputs_for_active_profile(&mut self) {
        let all_cfg = TrackerSettings::load(&self.tracker_cfg_path, trackers::registry());
        let cfg = all_cfg.for_profile(&self.active_profile_id);
        self.active_tracker = cfg
            .resolved_provider(trackers::registry())
            .map(|p| p.id().to_string());
        self.tracker_inputs = cfg.plugins;
        self.sync_interval_input = cfg
            .sync_interval_minutes
            .map(|m| m.to_string())
            .unwrap_or_default();
    }

    pub fn select_profile(&mut self, profile_id: &str) {
        if self.active_profile_id == profile_id {
            return;
        }
        if !self.profiles.iter().any(|p| p.id == profile_id) {
            return;
        }
        self.active_profile_id = profile_id.to_string();
        self.ui_settings.active_profile_id = self.active_profile_id.clone();
        self.save_ui_settings();
        self.open_workstream_id = None;
        self.selected_session_id = None;
        self.selected_ticket_id = None;
        self.session_fullscreen = false;
        self.graph_selection = GraphSelection::None;
        self.graph_fitted = false;
        self.tracker_project_filter = None;
        self.tracker_status_filter = None;
        self.tracker_priority_filter = None;
        self.tracker_assignee_filter = None;
        self.tracker_label_filter = None;
        self.board_host_filter = None;
        self.load_tracker_inputs_for_active_profile();
        self.reload_inner(false);
    }

    pub fn create_profile(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            self.profile_error = Some("Profile name cannot be empty.".into());
            return false;
        }
        if self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(name))
        {
            self.profile_error = Some(format!("A profile named \"{name}\" already exists."));
            return false;
        }
        let now = Utc::now().timestamp();
        let profile = Profile {
            id: format!("p-{}", uuid::Uuid::new_v4()),
            name: name.to_string(),
            created_at: now,
            updated_at: now,
        };
        match self.store.upsert_profile(&profile) {
            Ok(()) => {
                self.profile_error = None;
                self.new_profile_name.clear();
                self.reload_inner(false);
                self.select_profile(&profile.id);
                self.status_banner = Some(format!("Created profile \"{}\".", profile.name));
                true
            }
            Err(e) => {
                self.profile_error = Some(format!("Failed to create profile: {e:#}"));
                false
            }
        }
    }

    pub fn rename_profile(&mut self, profile_id: &str, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            self.profile_error = Some("Profile name cannot be empty.".into());
            return false;
        }
        if self
            .profiles
            .iter()
            .any(|p| p.id != profile_id && p.name.eq_ignore_ascii_case(name))
        {
            self.profile_error = Some(format!("A profile named \"{name}\" already exists."));
            return false;
        }
        let now = Utc::now().timestamp();
        match self.store.rename_profile(profile_id, name, now) {
            Ok(()) => {
                self.profile_error = None;
                self.editing_profile_id = None;
                self.editing_profile_name.clear();
                self.reload_inner(false);
                self.status_banner = Some(format!("Renamed profile to \"{name}\"."));
                true
            }
            Err(e) => {
                self.profile_error = Some(format!("Failed to rename profile: {e:#}"));
                false
            }
        }
    }

    pub fn delete_profile(&mut self, profile_id: &str) {
        if profile_id == DEFAULT_PROFILE_ID {
            self.profile_error = Some("The default profile cannot be deleted.".into());
            return;
        }
        let old_name = self.profile_name(profile_id);
        match self.store.delete_profile(profile_id) {
            Ok(()) => {
                // Remove per-profile tracker settings.
                let mut tracker_cfg =
                    TrackerSettings::load(&self.tracker_cfg_path, trackers::registry());
                tracker_cfg.remove_profile(profile_id);
                let _ = tracker_cfg.save(&self.tracker_cfg_path);

                // Reassign any remote servers assigned to this profile back to default.
                let mut servers_changed = false;
                for entry in &mut self.servers_cfg.remote {
                    if entry.profile_id == profile_id {
                        entry.profile_id = DEFAULT_PROFILE_ID.to_string();
                        servers_changed = true;
                    }
                }
                if servers_changed && let Some(path) = &self.servers_cfg_path {
                    let _ = self.servers_cfg.save(path);
                }

                self.pending_delete_profile_id = None;
                self.profile_error = None;
                if self.active_profile_id == profile_id {
                    self.active_profile_id = DEFAULT_PROFILE_ID.to_string();
                    self.ui_settings.active_profile_id = self.active_profile_id.clone();
                    self.save_ui_settings();
                    self.load_tracker_inputs_for_active_profile();
                }
                self.reload_inner(false);
                self.status_banner = Some(format!(
                    "Deleted profile \"{old_name}\". Its workstreams were moved to {}.",
                    self.profile_name(DEFAULT_PROFILE_ID)
                ));
            }
            Err(e) => {
                self.profile_error = Some(format!("Failed to delete profile: {e:#}"));
            }
        }
    }

    pub fn set_remote_server_profile(&mut self, server_id: &str, profile_id: &str) {
        if let Some(entry) = self.servers_cfg.remote.iter_mut().find(|e| e.id == server_id) {
            if entry.profile_id == profile_id {
                return;
            }
            entry.profile_id = profile_id.to_string();
            if let Some(path) = &self.servers_cfg_path {
                let _ = self.servers_cfg.save(path);
            }
            self.reload_inner(false);
        }
    }

    pub fn save_ui_settings(&mut self) {
        if let Some(path) = &self.ui_cfg_path
            && let Err(e) = self.ui_settings.save(path)
        {
            tracing::warn!("failed to save UI settings to {}: {e:#}", path.display());
        }
    }

    /// The keys that run `action`, for tooltips and hints.
    pub fn leader_hint(&self, action: LeaderAction) -> String {
        action.keys_with(&self.key_settings.leader)
    }

    /// Makes `chord` the leader and saves it.
    pub fn set_leader(&mut self, chord: Chord) {
        self.key_settings.leader = chord;
        if let Some(path) = &self.key_cfg_path
            && let Err(e) = self.key_settings.save(path)
        {
            self.status_banner = Some(format!("Failed to save keyboard settings: {e:#}"));
        }
    }

    // ---- notifications ----

    pub fn load_notification_settings(&mut self) {
        if let Some(path) = &self.notify_cfg_path {
            self.notification_settings = NotificationSettings::load(path);
        }
        self.manager
            .notifier()
            .set_settings(self.notification_settings.clone());
    }

    /// Applies the Settings form's notification choices and saves them.
    pub fn save_notification_settings(&mut self) {
        self.manager
            .notifier()
            .set_settings(self.notification_settings.clone());
        if let Some(path) = &self.notify_cfg_path
            && let Err(e) = self.notification_settings.save(path)
        {
            self.status_banner = Some(format!("Failed to save notification settings: {e:#}"));
        }
    }

    /// Plays the question ding sound asynchronously.
    pub fn play_question_ding(&self) {
        #[cfg(not(test))]
        loom_harness::sound::play_ding();
    }

    /// Tells the notifier what's on screen, so it can skip that session.
    fn update_attention(&self, ctx: &egui::Context) {
        self.manager.notifier().set_attention(Attention {
            window_focused: ctx.input(|i| i.focused),
            visible_session: self.open_session().map(|s| s.id.clone()),
        });
    }

    /// Opens the session a clicked notification was about.
    pub fn open_notified_session(&mut self, sid: &str) {
        if let Some(wid) = self.session(sid).map(|s| s.workstream_id.clone()) {
            self.open_workstream(&wid, Some(sid));
            return;
        }
        // If the session belongs to another profile, switch to that profile first.
        if let Ok(Some(sess)) = self.store.get_session(sid)
            && let Ok(Some(ws)) = self.store.get_workstream(&sess.workstream_id)
        {
            if ws.profile_id != self.active_profile_id {
                self.select_profile(&ws.profile_id);
            }
            self.open_workstream(&ws.id, Some(sid));
        }
    }

    // ---- lookups ----

    pub fn workstream(&self, id: &str) -> Option<&Workstream> {
        self.workstreams.iter().find(|u| u.id == id)
    }

    pub fn ticket(&self, id: &str) -> Option<&Ticket> {
        self.tickets.iter().find(|t| t.id == id)
    }

    pub fn ticket_for_workstream(&self, workstream: &Workstream) -> Option<&Ticket> {
        workstream.ticket_id.as_deref().and_then(|t| self.ticket(t))
    }

    pub fn workstream_for_ticket(&self, ticket_id: &str) -> Option<&Workstream> {
        self.workstreams
            .iter()
            .find(|u| u.ticket_id.as_deref() == Some(ticket_id))
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// Sessions in a workstream, oldest first.
    pub fn workstream_sessions(&self, workstream_id: &str) -> Vec<Session> {
        let mut v: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| s.workstream_id == workstream_id)
            .cloned()
            .collect();
        v.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        v
    }

    /// Non-archived sessions in a workstream, oldest first.
    pub fn visible_workstream_sessions(&self, workstream_id: &str) -> Vec<Session> {
        self.workstream_sessions(workstream_id)
            .into_iter()
            .filter(|s| !s.is_archived())
            .collect()
    }

    pub fn active_workstreams(&self) -> Vec<Workstream> {
        self.workstreams
            .iter()
            .filter(|u| u.status == WorkstreamStatus::Active)
            .cloned()
            .collect()
    }

    /// Non-archived sessions belonging to active workstreams.
    pub fn active_sessions(&self) -> Vec<Session> {
        self.sessions
            .iter()
            .filter(|s| {
                !s.is_archived()
                    && self.workstream(&s.workstream_id)
                    .is_some_and(|u| u.status == WorkstreamStatus::Active)
            })
            .cloned()
            .collect()
    }

    pub fn host(&self, id: &str) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    /// What a running session's terminal is running (`opencode`, `cargo`),
    /// without arguments. `None` when it isn't running or isn't known yet.
    pub fn session_program(&self, session: &Session) -> Option<String> {
        if !session.status.is_running() {
            return None;
        }
        if let Some(local) = self.manager.terminal(&session.id) {
            return local.program();
        }
        self.remote_session_program.get(&session.id).cloned()
    }

    pub fn host_label(&self, id: &str) -> String {
        self.host(id)
            .map(|h| h.name.clone())
            .unwrap_or_else(|| id.to_string())
    }

    /// "ENG-42 · Title" for ticketed workstreams, otherwise the workstream title.
    pub fn workstream_label(&self, workstream: &Workstream) -> String {
        match self.ticket_for_workstream(workstream) {
            Some(t) => format!("{} · {}", t.external_key, workstream.title),
            None => workstream.title.clone(),
        }
    }

    /// Active workstreams with a `blocks` link pointing at `workstream_id`.
    pub fn blocked_by(&self, workstream_id: &str) -> Vec<Workstream> {
        self.workstream_links
            .iter()
            .filter(|l| l.kind == WorkstreamLinkKind::Blocks && l.to_workstream_id == workstream_id)
            .filter_map(|l| self.workstream(&l.from_workstream_id))
            .filter(|u| u.status == WorkstreamStatus::Active)
            .cloned()
            .collect()
    }

    pub fn default_cwd_for_host(&self, host_id: &str) -> Option<String> {
        if let Some(root) = self.host(host_id).and_then(|h| h.default_repo_root.clone()) {
            return Some(root);
        }
        (self.host(host_id).map(|h| h.kind) == Some(HostKind::Local))
            .then(|| std::env::var("HOME").ok())
            .flatten()
    }

    pub fn is_local_host(&self, host_id: &str) -> bool {
        self.host(host_id).map(|h| h.kind) == Some(HostKind::Local)
    }

    /// The form a picker writes into, as (open, host_id, cwd).
    fn dir_target_form(&mut self, target: DirPickTarget) -> (bool, &str, &mut String) {
        match target {
            DirPickTarget::NewWorkstream => {
                let f = &mut self.new_workstream;
                (f.open, &f.host_id, &mut f.cwd)
            }
            DirPickTarget::EditWorkstream => {
                let f = &mut self.edit_workstream;
                (f.open, &f.host_id, &mut f.cwd)
            }
            DirPickTarget::AddSession => {
                let f = &mut self.add_session;
                (f.open, &f.host_id, &mut f.cwd)
            }
        }
    }

    /// Browses for the target form's directory on its host: the native picker
    /// for local hosts, the in-app SSH browser otherwise.
    pub fn browse_directory(&mut self, target: DirPickTarget, ctx: &egui::Context) {
        let (_, host_id, cwd) = self.dir_target_form(target);
        let (host_id, start) = (host_id.to_string(), cwd.clone());
        if self.is_local_host(&host_id) {
            self.pick_local_directory(target, host_id, &start, ctx);
        } else {
            self.open_dir_browser(target, host_id, &start);
        }
    }

    /// Opens the native folder picker off the UI thread, starting at `start`
    /// when it exists. The choice arrives as `DirectoryPicked`.
    fn pick_local_directory(
        &self,
        target: DirPickTarget,
        host_id: String,
        start: &str,
        ctx: &egui::Context,
    ) {
        let tx = self.ui_tx.clone();
        let ctx = ctx.clone();
        let start = Path::new(start.trim()).to_path_buf();
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title("Choose directory");
            if start.is_dir() {
                dialog = dialog.set_directory(&start);
            }
            if let Some(dir) = dialog.pick_folder() {
                let path = dir.to_string_lossy().into_owned();
                let _ = tx.blocking_send(UiEvent::DirectoryPicked { target, host_id, path });
                ctx.request_repaint();
            }
        });
    }

    pub fn open_dir_browser(&mut self, target: DirPickTarget, host_id: String, start: &str) {
        let start = start.trim();
        let query = match start {
            "" | "~" => "~/".to_string(),
            s if s.ends_with('/') => s.to_string(),
            s => format!("{s}/"),
        };
        let recent = self.recent_dirs(&host_id);
        self.dir_browser = DirBrowser {
            open: true,
            target,
            host_id,
            recent,
            generation: self.dir_browser.generation + 1,
            ..DirBrowser::default()
        };
        self.dir_browser.set_query(query);
        self.dir_browser_sync();
    }

    /// Distinct working directories used on `host_id`, most recent first.
    fn recent_dirs(&self, host_id: &str) -> Vec<String> {
        let mut used: Vec<(i64, &str)> = self
            .sessions
            .iter()
            .filter(|s| s.host_id == host_id)
            .map(|s| (s.updated_at, s.cwd.as_str()))
            .chain(
                self.workstreams
                    .iter()
                    .filter(|w| w.default_host_id == host_id)
                    .map(|w| (w.updated_at, w.default_cwd.as_str())),
            )
            .filter(|(_, d)| !d.trim().is_empty())
            .collect();
        used.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
        let mut out: Vec<String> = Vec::new();
        for (_, d) in used {
            let d = d.trim().trim_end_matches('/');
            if !d.is_empty() && !out.iter().any(|o| o == d) {
                out.push(d.to_string());
            }
        }
        out.truncate(6);
        out
    }

    /// Fetches the listing the query needs, plus the highlighted child so
    /// completing into it is instant. Call after the query changes.
    pub fn dir_browser_sync(&mut self) {
        if !self.dir_browser.open {
            return;
        }
        let key = self.dir_browser.base_key();
        self.request_dir_listing(key);
        let b = &self.dir_browser;
        let child = match (b.current(), b.highlighted()) {
            (Some(Ok(l)), Some(d)) => Some(join_dir(&l.path, &d.name)),
            _ => None,
        };
        if let Some(child) = child
            && self.dir_browser.pending.len() < 3
        {
            self.request_dir_listing(child);
        }
    }

    fn request_dir_listing(&mut self, key: String) {
        if self.dir_browser.listings.contains_key(&key) || self.dir_browser.pending.contains(&key) {
            return;
        }
        let host = self.host(&self.dir_browser.host_id).cloned();
        let b = &mut self.dir_browser;
        let Some(host) = host else {
            b.listings.insert(key, Err("Host no longer exists.".into()));
            return;
        };
        b.pending.insert(key.clone());
        let generation = b.generation;
        let tx = self.ui_tx.clone();
        if let Some(server_key) = host_server_key(&host.id).map(str::to_string) {
            let pool = self.pool.clone();
            let ctx = self.egui_ctx.clone();
            self.runtime.spawn(async move {
                let result = pool
                    .call(&server_key, "dir.list", &DirListParams { path: key.clone() })
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(UiEvent::DirListed { generation, key, result }).await;
                ctx.request_repaint();
            });
            return;
        }
        self.runtime.spawn(async move {
            let path = key.clone();
            let result = tokio::task::spawn_blocking(move || list_dirs(&host, &path))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| format!("{e:#}")));
            let _ = tx.send(UiEvent::DirListed { generation, key, result }).await;
        });
    }

    pub fn apply_dir_listing(&mut self, generation: u64, key: String, result: Result<DirListing, String>) {
        let b = &mut self.dir_browser;
        if !b.open || generation != b.generation {
            return;
        }
        b.pending.remove(&key);
        b.listings.insert(key, result);
        // A newly arrived listing may enable prefetching the highlighted child.
        self.dir_browser_sync();
    }

    /// Writes `path` into the browser's form and closes it.
    pub fn dir_browser_select(&mut self, path: String) {
        let b = std::mem::take(&mut self.dir_browser);
        self.dir_browser.generation = b.generation;
        self.apply_picked_directory(b.target, &b.host_id, path);
    }

    /// Writes a picked directory into its form, ignoring it if the form was
    /// closed or switched to another host while picking.
    pub fn apply_picked_directory(&mut self, target: DirPickTarget, host_id: &str, path: String) {
        let (open, form_host, cwd) = self.dir_target_form(target);
        if open && form_host == host_id {
            *cwd = path;
        }
    }

    // ---- event loop ----

    pub fn poll_events(&mut self) {
        let mut dirty = false;
        while let Ok((sid, ev)) = self.event_rx.try_recv() {
            if let HarnessEvent::LaunchFailed(msg) = &ev {
                let title = self.session(&sid).map(|s| s.title.clone()).unwrap_or_default();
                self.status_banner = Some(format!("Couldn't launch \"{title}\": {msg}"));
            }
            dirty = true;
        }
        while let Ok(ev) = self.ui_rx.try_recv() {
            match ev {
                UiEvent::Banner(msg) => self.status_banner = Some(msg),
                UiEvent::Reload => {}
                UiEvent::RemoteSynced(snap) => {
                    self.apply_remote_snapshot(*snap);
                }
                UiEvent::RemoteWorkstreamCreated(res) => self.finish_remote_workstream(res),
                UiEvent::RemoteSessionCreated(res) => self.finish_remote_session(res),
                UiEvent::RemoteDone(done) => {
                    self.apply_remote_snapshot(done.snapshot);
                    self.reload();
                    match done.result {
                        Ok(value) => (done.then)(self, value),
                        Err(msg) => self.status_banner = Some(msg),
                    }
                }
                UiEvent::ServerPaired(res) => {
                    self.add_server_busy = false;
                    match res {
                        Ok(entry) => {
                            self.add_server_uri.clear();
                            self.add_server_error = None;
                            self.status_banner = Some(format!("Paired Loom server {}", entry.name));
                            self.servers_cfg.remote.retain(|e| e.id != entry.id);
                            self.servers_cfg.remote.push(entry.clone());
                            if let Some(path) = &self.servers_cfg_path {
                                let _ = self.servers_cfg.save(path);
                            }
                            let pool = self.pool.clone();
                            self.runtime.spawn(async move {
                                pool.add_server(
                                    entry.id,
                                    entry.name,
                                    ServerEndpoint::Wss {
                                        address: entry.address,
                                        fingerprint: entry.fingerprint,
                                        token: entry.token,
                                    },
                                )
                                .await;
                            });
                        }
                        Err(err) => {
                            self.add_server_error = Some(err);
                        }
                    }
                }
                UiEvent::ArchiveInspected { workstream_id, reports } => {
                    if self.archive_form.workstream_id.as_deref() == Some(workstream_id.as_str()) {
                        self.archive_form.inspecting = false;
                        self.archive_form.reports = reports;
                    }
                }
                UiEvent::TicketDetailsLoaded { ticket_id, result } => {
                    if self.ticket_details_loading.as_deref() == Some(ticket_id.as_str()) {
                        self.ticket_details_loading = None;
                    }
                    match result {
                        Ok(details) => {
                            if self
                                .ticket_details_error
                                .as_ref()
                                .is_some_and(|(id, _)| id == &ticket_id)
                            {
                                self.ticket_details_error = None;
                            }
                            self.ticket_details_cache.insert(ticket_id, details);
                        }
                        Err(err) => {
                            self.ticket_details_error = Some((ticket_id, err));
                        }
                    }
                }
                UiEvent::DirectoryPicked { target, host_id, path } => {
                    self.apply_picked_directory(target, &host_id, path)
                }
                UiEvent::DirListed { generation, key, result } => self.apply_dir_listing(generation, key, result),
                UiEvent::HistoryLoaded { generation, host_id, result } => {
                    self.apply_history_loaded(generation, host_id, result)
                }
            }
            dirty = true;
        }
        if dirty {
            self.reload();
        }
        let mut clicked = Vec::new();
        if let Some(rx) = &mut self.notification_clicks {
            while let Ok(sid) = rx.try_recv() {
                clicked.push(sid);
            }
        }
        if let Some(sid) = clicked.last() {
            self.reload();
            self.open_notified_session(sid);
        }
    }

    /// Runs `method` on the server that owns the item being changed, then
    /// refreshes remote state and calls `then` if it worked. Failures show as
    /// "`failure`: reason", and nothing changes locally.
    fn remote_action(
        &self,
        server_key: String,
        method: &'static str,
        params: impl serde::Serialize + Send + Sync + 'static,
        failure: &'static str,
        then: impl FnOnce(&mut LoomApp, serde_json::Value) + Send + 'static,
    ) {
        let pool = self.pool.clone();
        let work = async move { pool.call(&server_key, method, &params).await };
        self.remote_task(work, failure, then);
    }

    /// [`Self::remote_action`] for work that takes more than one call.
    fn remote_task(
        &self,
        work: impl Future<Output = anyhow::Result<serde_json::Value>> + Send + 'static,
        failure: &'static str,
        then: impl FnOnce(&mut LoomApp, serde_json::Value) + Send + 'static,
    ) {
        let pool = self.pool.clone();
        let ui_tx = self.ui_tx.clone();
        let ctx = self.egui_ctx.clone();
        self.runtime.spawn(async move {
            let result = work.await.map_err(|e| format!("{failure}: {}", remote_error(&e)));
            let snapshot = fetch_remote_snapshot(&pool).await;
            let done = RemoteDone { result, snapshot, then: Box::new(then) };
            let _ = ui_tx.send(UiEvent::RemoteDone(Box::new(done))).await;
            ctx.request_repaint();
        });
    }

    fn workstream_server_key(&self, workstream_id: &str) -> Option<String> {
        self.workstream_server.get(workstream_id).cloned()
    }

    fn detect_new_remote_questions(&mut self, snap: &RemoteSnapshot) -> bool {
        let mut has_new_unmuted = false;
        for q in &snap.questions {
            if self.seen_remote_question_ids.contains(&q.id) {
                continue;
            }
            let from_seeded_server = snap
                .question_server
                .get(&q.id)
                .is_some_and(|key| self.seeded_remote_servers.contains(key));
            if !from_seeded_server {
                continue;
            }
            let muted = snap
                .sessions
                .iter()
                .find(|s| s.id == q.session_id)
                .is_some_and(|s| {
                    s.muted
                        || snap
                            .workstreams
                            .iter()
                            .find(|w| w.id == s.workstream_id)
                            .is_some_and(|w| w.muted)
                });
            if !muted {
                has_new_unmuted = true;
            }
        }

        self.seen_remote_question_ids = snap.questions.iter().map(|q| q.id.clone()).collect();
        self.seeded_remote_servers = snap
            .statuses
            .iter()
            .filter(|st| matches!(st.state, loom_client::ConnectionState::Connected(_)))
            .map(|st| st.key.clone())
            .collect();

        has_new_unmuted && self.notification_settings.question_sound
    }

    fn apply_remote_snapshot(&mut self, snap: RemoteSnapshot) {
        if self.detect_new_remote_questions(&snap) {
            #[cfg(test)]
            {
                self.remote_question_dings += 1;
            }
            self.play_question_ding();
        }
        self.server_statuses = snap.statuses;
        self.remote_hosts = snap.hosts;
        self.remote_workstreams = snap.workstreams;
        self.remote_sessions = snap.sessions;
        self.remote_links = snap.links;
        self.remote_questions = snap.questions;
        self.remote_tickets = snap.tickets;
        self.workstream_server = snap.workstream_server;
        self.session_server = snap.session_server;
        self.question_server = snap.question_server;
        self.ticket_server = snap.ticket_server;
        self.remote_session_program = snap.session_program;
    }

    pub fn reload(&mut self) {
        self.reload_inner(true);
    }

    fn reload_inner(&mut self, track_unseen: bool) {
        self.profiles = self.store.list_profiles().unwrap_or_default();
        if !self.profiles.iter().any(|p| p.id == self.active_profile_id) {
            self.active_profile_id = self
                .profiles
                .first()
                .map(|p| p.id.clone())
                .unwrap_or_else(|| DEFAULT_PROFILE_ID.to_string());
        }
        let active_profile = self.active_profile_id.clone();

        let server_profiles: HashMap<&str, &str> = self
            .servers_cfg
            .remote
            .iter()
            .map(|s| (s.id.as_str(), s.profile_id.as_str()))
            .collect();
        let server_profile_for = |sk: &str| -> &str {
            server_profiles
                .get(sk)
                .copied()
                .unwrap_or(DEFAULT_PROFILE_ID)
        };

        self.hosts = self.store.list_hosts().unwrap_or_default();
        for h in &self.remote_hosts {
            let belongs = host_server_key(&h.id)
                .is_none_or(|sk| server_profile_for(sk) == active_profile.as_str());
            if belongs && !self.hosts.iter().any(|x| x.id == h.id) {
                self.hosts.push(h.clone());
            }
        }

        let all_local_tickets = self.store.list_tickets().unwrap_or_default();
        self.tickets = all_local_tickets
            .into_iter()
            .filter(|t| t.profile_id == active_profile)
            .collect();
        for t in &self.remote_tickets {
            let belongs = self
                .ticket_server
                .get(&t.id)
                .is_some_and(|sk| server_profile_for(sk) == active_profile.as_str());
            if belongs && !self.tickets.iter().any(|x| x.id == t.id) {
                self.tickets.push(t.clone());
            }
        }

        let all_local_workstreams = self.store.list_workstreams(true).unwrap_or_default();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for w in &all_local_workstreams {
            if w.status == WorkstreamStatus::Active {
                *counts.entry(w.profile_id.clone()).or_insert(0) += 1;
            }
        }
        for w in &self.remote_workstreams {
            if w.status == WorkstreamStatus::Active
                && let Some(sk) = self.workstream_server.get(&w.id)
            {
                let pid = server_profile_for(sk);
                *counts.entry(pid.to_string()).or_insert(0) += 1;
            }
        }
        self.profile_workstream_counts = counts;

        self.workstreams = all_local_workstreams
            .into_iter()
            .filter(|w| w.profile_id == active_profile)
            .collect();
        for w in &self.remote_workstreams {
            if self
                .workstream_server
                .get(&w.id)
                .is_some_and(|sk| server_profile_for(sk) == active_profile.as_str())
            {
                self.workstreams.push(w.clone());
            }
        }
        self.workstreams.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

        let visible_ws: HashSet<&str> = self.workstreams.iter().map(|w| w.id.as_str()).collect();

        self.workstream_links = self
            .store
            .list_workstream_links()
            .unwrap_or_default()
            .into_iter()
            .chain(self.remote_links.iter().cloned())
            .filter(|l| {
                visible_ws.contains(l.from_workstream_id.as_str())
                    && visible_ws.contains(l.to_workstream_id.as_str())
            })
            .collect();

        let next_sessions: Vec<Session> = self
            .store
            .list_sessions(None)
            .unwrap_or_default()
            .into_iter()
            .chain(self.remote_sessions.iter().cloned())
            .filter(|s| visible_ws.contains(s.workstream_id.as_str()))
            .collect();
        let before = std::mem::replace(&mut self.sessions, next_sessions);
        if track_unseen {
            update_unseen_idle(&mut self.unseen_idle, &before, &self.sessions);
        }

        self.pending_questions = self
            .store
            .list_questions(Some(QuestionStatus::Pending), None)
            .unwrap_or_default()
            .into_iter()
            .chain(self.remote_questions.iter().cloned())
            .filter(|q| visible_ws.contains(q.workstream_id.as_str()))
            .collect();
        let live_qids: HashSet<&str> = self
            .pending_questions
            .iter()
            .map(|q| q.id.as_str())
            .collect();
        self.question_drafts
            .retain(|qid, _| live_qids.contains(qid.as_str()));
        self.collapsed_questions
            .retain(|qid| live_qids.contains(qid.as_str()));
        if self.graph_node_drag.is_none() {
            self.graph_positions = self.store.load_graph_positions().unwrap_or_default();
        }
        if let Some(sid) = &self.selected_session_id
            && !self.sessions.iter().any(|s| &s.id == sid)
        {
            self.selected_session_id = None;
        }
        if let Some(uid) = &self.open_workstream_id
            && !self.workstreams.iter().any(|u| &u.id == uid)
        {
            self.open_workstream_id = None;
        }
        self.mark_open_session_seen(self.egui_ctx.input(|i| i.focused));
        self.reload_remote_devices();
    }

    // ---- remote control ----

    /// Re-reads paired devices, and closes the pairing QR code once it's used.
    fn reload_remote_devices(&mut self) {
        let Some(remote) = &self.remote else { return };
        let before: HashSet<String> = self.remote_form.devices.iter().map(|d| d.id.clone()).collect();
        self.remote_form.devices = remote.devices().unwrap_or_default();
        if self.remote_form.pairing.is_some() && remote.current_pairing().is_none() {
            self.remote_form.pairing = None;
            if let Some(new) = self.remote_form.devices.iter().find(|d| !before.contains(&d.id)) {
                self.status_banner = Some(format!("Paired {} with Remote Control", new.name));
            }
        }
    }

    pub fn remote_set_enabled(&mut self, enabled: bool) {
        let Some(remote) = self.remote.clone() else { return };
        self.remote_form.pairing = None;
        self.remote_form.error = remote.set_enabled(enabled).err().map(|e| format!("{e:#}"));
    }

    /// Applies the listen address and port inputs and restarts Remote Control.
    pub fn remote_apply_address(&mut self) {
        let Some(remote) = self.remote.clone() else { return };
        let port: u16 = match self.remote_form.port_input.trim().parse() {
            Ok(p) if p > 0 => p,
            _ => {
                self.remote_form.error = Some("The port must be a number from 1 to 65535".into());
                return;
            }
        };
        let bind = self.remote_form.bind_input.trim();
        if !bind.is_empty() && bind.parse::<std::net::IpAddr>().is_err() {
            self.remote_form.error = Some(format!("{bind} isn't an IP address"));
            return;
        }
        let mut s = remote.settings();
        s.port = port;
        s.bind_address = (!bind.is_empty()).then(|| bind.to_string());
        self.remote_form.pairing = None;
        self.remote_form.error = remote.update_settings(s).err().map(|e| format!("{e:#}"));
    }

    pub fn remote_begin_pairing(&mut self) {
        let Some(remote) = self.remote.clone() else { return };
        match remote
            .begin_pairing()
            .and_then(|info| QrMatrix::encode(&info.uri).map(|qr| (info, qr)))
        {
            Ok(pair) => {
                self.remote_form.pairing = Some(pair);
                self.remote_form.error = None;
            }
            Err(e) => self.remote_form.error = Some(format!("{e:#}")),
        }
    }

    pub fn remote_cancel_pairing(&mut self) {
        if let Some(remote) = &self.remote {
            remote.cancel_pairing();
        }
        self.remote_form.pairing = None;
    }

    pub fn remote_revoke(&mut self, device_id: &str) {
        let Some(remote) = self.remote.clone() else { return };
        self.remote_form.pending_revoke_id = None;
        self.remote_form.error = remote.revoke(device_id).err().map(|e| format!("{e:#}"));
        self.reload_remote_devices();
    }

    // ---- navigation ----

    pub fn select_session(&mut self, sid: &str) {
        self.selected_session_id = Some(sid.to_string());
        self.unseen_idle.remove(sid);
        self.focus_terminal = true;
        self.manager.reclaim_remote_size(sid);
        if let Some(server_key) = self.session_server.get(sid).cloned() {
            self.unsubscribe_remote_terminals_except(Some((&server_key, sid)));
            self.ensure_remote_terminal_subscribed(&server_key, sid);
        } else {
            self.unsubscribe_remote_terminals_except(None);
        }
    }

    fn unsubscribe_remote_terminals_except(&self, keep: Option<(&str, &str)>) {
        let removed: Vec<(String, String)> = {
            let mut map = self.remote_terminals.lock().expect("remote terminals lock");
            let to_remove: Vec<(String, String)> = map
                .keys()
                .filter(|(sk, sid)| {
                    keep.is_none_or(|(k_sk, k_sid)| sk.as_str() != k_sk || sid.as_str() != k_sid)
                })
                .cloned()
                .collect();
            for key in &to_remove {
                map.remove(key);
            }
            to_remove
        };
        for (sk, sid) in removed {
            let pool = self.pool.clone();
            self.runtime.spawn(async move {
                let _: anyhow::Result<serde_json::Value> = pool
                    .call(
                        &sk,
                        "terminal.stream.unsubscribe",
                        &serde_json::json!({"session_id": sid}),
                    )
                    .await;
            });
        }
    }

    /// Returns the live terminal (local or remote `loomd` byte stream) for `sid`.
    pub fn session_terminal(&self, sid: &str) -> Option<SessionTerminal> {
        if let Some(local) = self.manager.terminal(sid) {
            return Some(SessionTerminal::Local(local));
        }
        let server_key = self.session_server.get(sid)?;
        let term = self
            .remote_terminals
            .lock()
            .expect("remote terminals lock")
            .get(&(server_key.clone(), sid.to_string()))
            .cloned()?;
        Some(SessionTerminal::Remote(term))
    }

    /// Asks the server to stream a session's terminal, starting with its current state.
    fn subscribe_remote_terminal(&self, server_key: String, sid: String) {
        let pool = self.pool.clone();
        self.runtime.spawn(async move {
            let _: anyhow::Result<serde_json::Value> = pool
                .call(
                    &server_key,
                    "terminal.stream.subscribe",
                    &SessionIdParams { session_id: sid },
                )
                .await;
        });
    }

    fn ensure_remote_terminal_subscribed(&self, server_key: &str, sid: &str) {
        let key = (server_key.to_string(), sid.to_string());
        {
            let mut map = self.remote_terminals.lock().expect("remote terminals lock");
            if let Some(existing) = map.get(&key)
                && existing.is_attached()
            {
                existing.reclaim_size();
                return;
            }
            let ctx = self.egui_ctx.clone();
            let on_repaint: loom_term::RepaintCallback = Arc::new(move || ctx.request_repaint());
            let term = Arc::new(RemoteTerminal::new(
                self.pool.clone(),
                self.runtime.handle().clone(),
                server_key.to_string(),
                sid.to_string(),
                on_repaint,
            ));
            map.insert(key, term);
        }
        let pool = self.pool.clone();
        let sk = server_key.to_string();
        let sid = sid.to_string();
        self.runtime.spawn(async move {
            let _: anyhow::Result<serde_json::Value> = pool
                .call(&sk, "terminal.stream.subscribe", &serde_json::json!({"session_id": sid}))
                .await;
        });
    }

    /// Connects `self.pool` to every enabled remote `loomd` server in
    /// `self.servers_cfg` and pumps events/snapshots into the UI.
    fn start_remote_pool(&self) {
        let pool = self.pool.clone();
        let entries = self.servers_cfg.remote.clone();
        let ui_tx = self.ui_tx.clone();
        let ctx = self.egui_ctx.clone();
        let terminals = self.remote_terminals.clone();

        self.runtime.spawn(async move {
            let mut events = pool.subscribe_events();
            for entry in entries.into_iter().filter(|e| e.enabled) {
                pool.add_server(
                    entry.id,
                    entry.name,
                    ServerEndpoint::Wss {
                        address: entry.address,
                        fingerprint: entry.fingerprint,
                        token: entry.token,
                    },
                )
                .await;
            }

            let sync_notify = Arc::new(tokio::sync::Notify::new());
            {
                let pool = pool.clone();
                let ui_tx = ui_tx.clone();
                let ctx = ctx.clone();
                let sync_notify = sync_notify.clone();
                tokio::spawn(async move {
                    loop {
                        sync_notify.notified().await;
                        let snap = fetch_remote_snapshot(&pool).await;
                        if ui_tx.send(UiEvent::RemoteSynced(Box::new(snap))).await.is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                });
            }

            let resync_terminals = |filter_server: Option<&str>| {
                let keys: Vec<(String, String)> = terminals
                    .lock()
                    .expect("remote terminals lock")
                    .iter()
                    .filter(|((sk, _), t)| {
                        t.is_attached() && filter_server.is_none_or(|f| f == sk)
                    })
                    .map(|(k, _)| k.clone())
                    .collect();
                for (sk, sid) in keys {
                    let pool = pool.clone();
                    tokio::spawn(async move {
                        let _: anyhow::Result<serde_json::Value> = pool
                            .call(
                                &sk,
                                "terminal.stream.subscribe",
                                &serde_json::json!({"session_id": sid}),
                            )
                            .await;
                    });
                }
            };

            loop {
                match events.recv().await {
                    Ok(ServerEvent::TerminalStreamInit { server_key, init }) => {
                        if let Ok(bytes) =
                            base64::engine::general_purpose::STANDARD.decode(&init.data_b64)
                            && let Some(term) = terminals
                                .lock()
                                .expect("remote terminals lock")
                                .get(&(server_key, init.session_id))
                                .cloned()
                        {
                            term.apply_init(init.cols, init.rows, init.remote_sized, &bytes);
                        }
                    }
                    Ok(ServerEvent::TerminalBytes { server_key, chunk }) => {
                        if let Ok(bytes) =
                            base64::engine::general_purpose::STANDARD.decode(&chunk.data_b64)
                            && let Some(term) = terminals
                                .lock()
                                .expect("remote terminals lock")
                                .get(&(server_key, chunk.session_id))
                                .cloned()
                        {
                            let resize = chunk.cols.zip(chunk.rows);
                            term.apply_bytes(chunk.reset, resize, &bytes);
                            if resize.is_some() {
                                ctx.request_repaint();
                            }
                        }
                    }
                    Ok(ServerEvent::TerminalClosed {
                        server_key,
                        session_id,
                    }) => {
                        if let Some(term) = terminals
                            .lock()
                            .expect("remote terminals lock")
                            .get(&(server_key, session_id))
                            .cloned()
                        {
                            term.mark_closed();
                            ctx.request_repaint();
                        }
                    }
                    Ok(ServerEvent::Connected { server_key, .. }) => {
                        resync_terminals(Some(&server_key));
                        sync_notify.notify_one();
                    }
                    Ok(
                        ServerEvent::Disconnected { .. }
                        | ServerEvent::SessionUpdated { .. }
                        | ServerEvent::QuestionCreated { .. }
                        | ServerEvent::StateChanged { .. },
                    ) => {
                        sync_notify.notify_one();
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        resync_terminals(None);
                        sync_notify.notify_one();
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    pub fn pair_remote_server(&mut self) {
        let uri = self.add_server_uri.trim().to_string();
        if uri.is_empty() || self.add_server_busy {
            return;
        }
        let parsed = match parse_pairing_uri(&uri) {
            Ok(p) => p,
            Err(e) => {
                self.add_server_error = Some(format!("{e:#}"));
                return;
            }
        };
        self.add_server_busy = true;
        self.add_server_error = None;
        let ui_tx = self.ui_tx.clone();
        let ctx = self.egui_ctx.clone();
        let device_name = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .map(|s| format!("loom-desktop ({})", s.trim()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "loom-desktop".into());
        let active_profile_id = self.active_profile_id.clone();
        self.runtime.spawn(async move {
            let res = pair_remote(
                &parsed.address,
                &parsed.code,
                &device_name,
                &parsed.fingerprint,
            )
            .await
            .and_then(|welcome| {
                let token = welcome
                    .token
                    .ok_or_else(|| anyhow::anyhow!("server did not return a pairing token"))?;
                Ok(RemoteServerEntry {
                    id: welcome.server_id.unwrap_or(welcome.device_id),
                    name: if welcome.server_name.is_empty() {
                        parsed.server_name
                    } else {
                        welcome.server_name
                    },
                    address: parsed.address,
                    fingerprint: parsed.fingerprint,
                    token,
                    enabled: true,
                    profile_id: active_profile_id,
                })
            })
            .map_err(|e| format!("{e:#}"));
            let _ = ui_tx.send(UiEvent::ServerPaired(res)).await;
            ctx.request_repaint();
        });
    }

    pub fn remove_remote_server(&mut self, server_id: &str) {
        self.pending_remove_server_id = None;
        self.servers_cfg.remote.retain(|e| e.id != server_id);
        if let Some(path) = &self.servers_cfg_path {
            let _ = self.servers_cfg.save(path);
        }
        let pool = self.pool.clone();
        let ui_tx = self.ui_tx.clone();
        let ctx = self.egui_ctx.clone();
        let sid = server_id.to_string();
        self.runtime.spawn(async move {
            pool.remove_server(&sid).await;
            let snap = fetch_remote_snapshot(&pool).await;
            let _ = ui_tx.send(UiEvent::RemoteSynced(Box::new(snap))).await;
            ctx.request_repaint();
        });
    }

    /// Clears the unseen-idle bubble of the session on screen while the window has focus.
    pub fn mark_open_session_seen(&mut self, window_focused: bool) {
        if !window_focused {
            return;
        }
        if let Some(sid) = self.open_session().map(|s| s.id.clone()) {
            self.unseen_idle.remove(&sid);
        }
    }

    pub fn is_unseen_idle(&self, sid: &str) -> bool {
        self.unseen_idle.contains(sid)
    }

    /// How many of a workstream's visible sessions have an unseen-idle bubble.
    pub fn unseen_idle_count(&self, workstream_id: &str) -> usize {
        self.sessions
            .iter()
            .filter(|s| {
                s.workstream_id == workstream_id && !s.is_archived() && self.unseen_idle.contains(&s.id)
            })
            .count()
    }

    /// Opens a workstream's detail modal, selecting `session` or keeping the current
    /// selection if it belongs to this workstream.
    pub fn open_workstream(&mut self, workstream_id: &str, session: Option<&str>) {
        self.open_workstream_id = Some(workstream_id.to_string());
        let target = session.map(str::to_string).or_else(|| {
            let keep = self
                .selected_session_id
                .as_deref()
                .and_then(|sid| self.session(sid))
                .is_some_and(|s| s.workstream_id == workstream_id);
            if keep {
                self.selected_session_id.clone()
            } else {
                self.visible_workstream_sessions(workstream_id).last().map(|s| s.id.clone())
            }
        });
        match target {
            Some(sid) => self.select_session(&sid),
            None => self.selected_session_id = None,
        }
    }

    pub fn close_workstream(&mut self) {
        self.open_workstream_id = None;
        self.session_fullscreen = false;
        self.unsubscribe_remote_terminals_except(None);
    }

    /// Pending agent questions raised by one session, oldest first.
    pub fn session_questions(&self, sid: &str) -> Vec<Question> {
        self.pending_questions
            .iter()
            .filter(|q| q.session_id == sid)
            .cloned()
            .collect()
    }

    /// The session currently displayed in the open workstream modal or fullscreen view.
    pub fn visible_session_id(&self) -> Option<String> {
        if let Some(sess) = self.fullscreen_session() {
            return Some(sess.id.clone());
        }
        let wid = self.open_workstream_id.as_deref()?;
        let sid = self.selected_session_id.as_deref()?;
        let sess = self.session(sid)?;
        (sess.workstream_id == wid).then(|| sess.id.clone())
    }

    /// Uncollapsed pending questions for the currently visible session, oldest first.
    pub fn active_session_modal_questions(&self) -> Vec<Question> {
        let Some(sid) = self.visible_session_id() else {
            return Vec::new();
        };
        self.pending_questions
            .iter()
            .filter(|q| q.session_id == sid && !self.collapsed_questions.contains(&q.id))
            .cloned()
            .collect()
    }

    pub fn has_active_question_modal(&self) -> bool {
        !self.active_session_modal_questions().is_empty()
    }

    pub fn has_pending_question(&self, sid: &str) -> bool {
        self.pending_questions.iter().any(|q| q.session_id == sid)
    }

    pub fn set_question_collapsed(&mut self, question_id: &str, collapsed: bool) {
        if collapsed {
            self.collapsed_questions.insert(question_id.to_string());
        } else {
            self.collapsed_questions.remove(question_id);
        }
    }

    pub fn submit_question_answer(
        &mut self,
        question_id: &str,
        selected_ids: Vec<String>,
        custom_text: Option<String>,
    ) {
        if let Some(server_key) = self.question_server.get(question_id).cloned() {
            let pool = self.pool.clone();
            let qid = question_id.to_string();
            let ui_tx = self.ui_tx.clone();
            let ctx = self.egui_ctx.clone();
            self.question_drafts.remove(question_id);
            self.runtime.spawn(async move {
                let res: anyhow::Result<serde_json::Value> = pool
                    .call(
                        &server_key,
                        "question.answer",
                        &QuestionAnswerParams {
                            question_id: qid,
                            selected_ids,
                            custom_text,
                        },
                    )
                    .await;
                if let Err(e) = res {
                    let _ = ui_tx
                        .send(UiEvent::Banner(format!("Could not answer question: {e:#}")))
                        .await;
                }
                let snap = fetch_remote_snapshot(&pool).await;
                let _ = ui_tx.send(UiEvent::RemoteSynced(Box::new(snap))).await;
                ctx.request_repaint();
            });
            return;
        }
        match self
            .manager
            .answer_question(question_id, selected_ids, custom_text)
        {
            Ok(_) => {
                self.question_drafts.remove(question_id);
                self.reload();
            }
            Err(e) => {
                self.question_drafts
                    .entry(question_id.to_string())
                    .or_default()
                    .error = Some(format!("{e:#}"));
            }
        }
    }

    pub fn dismiss_question(&mut self, question_id: &str) {
        if let Some(server_key) = self.question_server.get(question_id).cloned() {
            let pool = self.pool.clone();
            let qid = question_id.to_string();
            let ui_tx = self.ui_tx.clone();
            let ctx = self.egui_ctx.clone();
            self.question_drafts.remove(question_id);
            self.runtime.spawn(async move {
                let res: anyhow::Result<serde_json::Value> = pool
                    .call(
                        &server_key,
                        "question.dismiss",
                        &QuestionIdParams { question_id: qid },
                    )
                    .await;
                if let Err(e) = res {
                    let _ = ui_tx
                        .send(UiEvent::Banner(format!("Could not dismiss question: {e:#}")))
                        .await;
                }
                let snap = fetch_remote_snapshot(&pool).await;
                let _ = ui_tx.send(UiEvent::RemoteSynced(Box::new(snap))).await;
                ctx.request_repaint();
            });
            return;
        }
        match self.manager.dismiss_question(question_id) {
            Ok(_) => {
                self.question_drafts.remove(question_id);
                self.reload();
            }
            Err(e) => {
                self.question_drafts
                    .entry(question_id.to_string())
                    .or_default()
                    .error = Some(format!("{e:#}"));
            }
        }
    }

    pub fn save_hub_position(&self, workstream_id: &str) {
        if let Some(&pos) = self.graph_positions.hubs.get(workstream_id) {
            let _ = self.store.set_hub_position(workstream_id, pos);
        }
    }

    pub fn save_satellite_offset(&self, session_id: &str) {
        if let Some(&offset) = self.graph_positions.satellites.get(session_id) {
            let _ = self.store.set_satellite_offset(session_id, offset);
        }
    }

    pub fn reset_graph_positions(&mut self) {
        self.graph_positions = GraphPositions::default();
        let _ = self.store.clear_graph_positions();
        self.graph_fitted = false;
    }

    /// The session shown in the open workstream's terminal pane, if any.
    pub fn open_session(&self) -> Option<&Session> {
        let uid = self.open_workstream_id.as_deref()?;
        let sid = self.selected_session_id.as_deref()?;
        self.session(sid).filter(|s| s.workstream_id == uid)
    }

    /// The session currently filling the window, if fullscreen is active and
    /// still has a session to show.
    pub fn fullscreen_session(&self) -> Option<&Session> {
        if self.session_fullscreen {
            self.open_session()
        } else {
            None
        }
    }

    /// Toggles fullscreen for the open workstream's selected session. Does nothing
    /// when no session is open.
    pub fn toggle_session_fullscreen(&mut self) {
        if self.session_fullscreen {
            self.session_fullscreen = false;
        } else if self.open_session().is_some() {
            self.session_fullscreen = true;
        } else {
            return;
        }
        self.focus_terminal = true;
        if let Some(sid) = self.selected_session_id.clone() {
            self.manager.reclaim_remote_size(&sid);
            if let Some(SessionTerminal::Remote(t)) = self.session_terminal(&sid) {
                t.reclaim_size();
            }
        }
    }

    /// Whether a secondary dialog modal (other than an in-session question modal) is open.
    pub fn has_non_question_sub_modal(&self) -> bool {
        self.new_workstream.open
            || self.edit_workstream.open
            || self.pending_delete_workstream_id.is_some()
            || self.rename_session.open
            || self.add_session.open
            || self.dir_browser.open
            || self.session_history.open
            || self.link_form.open
            || self.attach_form.open
            || self.archive_form.workstream_id.is_some()
            || self.add_host.open
            || self.pending_delete_session_id.is_some()
            || self.pending_archive_session_id.is_some()
    }

    /// Whether a secondary dialog modal is currently open above the main UI / workstream modal.
    pub fn has_sub_modal(&self) -> bool {
        self.has_non_question_sub_modal() || self.has_active_question_modal()
    }

    // ---- session history ----

    /// Opens the Session History modal and refreshes past agent sessions across all hosts.
    pub fn open_session_history(&mut self) {
        self.session_history.open = true;
        self.session_history.focus_search = true;
        self.session_history.selected = 0;
        self.refresh_session_history();
    }

    /// Queries every configured host in the background for past agent sessions.
    pub fn refresh_session_history(&mut self) {
        self.session_history.generation = self.session_history.generation.wrapping_add(1);
        let generation = self.session_history.generation;
        self.session_history.loading_hosts.clear();
        self.session_history.failed_hosts.clear();

        #[cfg(test)]
        if self.skip_history_fetch {
            return;
        }

        let hosts = self.hosts.clone();
        for host in hosts {
            let host_id = host.id.clone();
            self.session_history.loading_hosts.insert(host_id.clone());
            let tx = self.ui_tx.clone();
            let ctx = self.egui_ctx.clone();
            if let Some(server_key) = host_server_key(&host_id).map(str::to_string) {
                let pool = self.pool.clone();
                self.runtime.spawn(async move {
                    let result = pool
                        .call(&server_key, "history.list", &serde_json::json!({}))
                        .await
                        .map_err(|e| remote_error(&e));
                    let _ = tx.send(UiEvent::HistoryLoaded { generation, host_id, result }).await;
                    ctx.request_repaint();
                });
                continue;
            }
            self.runtime.spawn(async move {
                let result = tokio::task::spawn_blocking(move || list_history(&host))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| format!("{e:#}")));
                let _ = tx
                    .send(UiEvent::HistoryLoaded {
                        generation,
                        host_id,
                        result,
                    })
                    .await;
                ctx.request_repaint();
            });
        }
    }

    pub fn apply_history_loaded(
        &mut self,
        generation: u64,
        host_id: String,
        result: Result<Vec<HistorySession>, String>,
    ) {
        if generation != self.session_history.generation {
            return;
        }
        self.session_history.loading_hosts.remove(&host_id);
        match result {
            Ok(entries) => {
                self.session_history.failed_hosts.remove(&host_id);
                self.session_history.entries_by_host.insert(host_id, entries);
            }
            Err(err) => {
                self.session_history.failed_hosts.insert(host_id, err);
            }
        }
    }

    /// Matches a historical entry against Loom's tracked sessions to see whether it is
    /// already open in an active workstream or was previously archived.
    fn match_loom_session(&self, host_id: &str, entry: &HistorySession) -> (Option<String>, bool, Option<String>) {
        let key = (host_id.to_string(), entry.agent, entry.id.clone());
        if let Some(sid) = self.session_history.reopened_sessions.get(&key)
            && let Some(sess) = self.session(sid)
        {
            let ws = self.workstream(&sess.workstream_id);
            let ws_title = ws.map(|w| self.workstream_label(w));
            let ws_active = ws.is_some_and(|w| w.status == WorkstreamStatus::Active);
            if !sess.is_archived() && ws_active {
                return (Some(sess.id.clone()), false, ws_title);
            }
            return (None, true, ws_title);
        }

        let short_title = truncate_title(&entry.title, 40).to_lowercase();
        let full_title = entry.title.trim().to_lowercase();
        let entry_dir = entry.dir.trim().trim_end_matches('/');

        let mut archived_match: Option<Option<String>> = None;
        for sess in &self.sessions {
            if sess.host_id != host_id {
                continue;
            }
            let sess_dir = sess
                .worktree_path
                .as_deref()
                .unwrap_or(&sess.cwd)
                .trim()
                .trim_end_matches('/');
            if !entry_dir.is_empty() && sess_dir != entry_dir {
                continue;
            }
            let st = sess.title.trim().to_lowercase();
            let title_matches = !st.is_empty()
                && (st == full_title || st == short_title || full_title.contains(&st));
            if !title_matches {
                continue;
            }
            let ws = self.workstream(&sess.workstream_id);
            let ws_title = ws.map(|w| self.workstream_label(w));
            let ws_active = ws.is_some_and(|w| w.status == WorkstreamStatus::Active);
            if !sess.is_archived() && ws_active && sess.status.is_running() {
                return (Some(sess.id.clone()), false, ws_title);
            }
            if (sess.is_archived() || !ws_active) && archived_match.is_none() {
                archived_match = Some(ws_title);
            }
        }
        if let Some(ws_title) = archived_match {
            return (None, true, ws_title);
        }
        (None, false, None)
    }

    /// Filtered and sorted session history rows (newest first, capped at `HISTORY_VISIBLE_LIMIT`).
    pub fn filtered_history_rows(&self) -> (Vec<HistoryRow>, usize) {
        let h = &self.session_history;
        let mut all = Vec::new();
        for host in &self.hosts {
            if let Some(filter_host) = h.host_filter.as_deref()
                && host.id != filter_host
            {
                continue;
            }
            let Some(entries) = h.entries_by_host.get(&host.id) else {
                continue;
            };
            for entry in entries {
                if let Some(agent_filter) = h.agent_filter
                    && entry.agent != agent_filter
                {
                    continue;
                }
                let (open_session_id, archived_in_loom, workstream_title) =
                    self.match_loom_session(&host.id, entry);
                if h.archived_only && !archived_in_loom {
                    continue;
                }
                let extra = workstream_title.as_deref().unwrap_or("");
                if !matches_query(entry, &host.name, extra, &h.query) {
                    continue;
                }
                all.push(HistoryRow {
                    host_id: host.id.clone(),
                    host_name: host.name.clone(),
                    session: entry.clone(),
                    open_session_id,
                    archived_in_loom,
                    workstream_title,
                });
            }
        }
        all.sort_by(|a, b| b.session.time_ms.cmp(&a.session.time_ms));
        let total = all.len();
        all.truncate(HISTORY_VISIBLE_LIMIT);
        (all, total)
    }

    /// Which agent harnesses appear in the currently cached history across all hosts.
    pub fn history_available_agents(&self) -> Vec<HistoryAgent> {
        let present: HashSet<HistoryAgent> = self
            .session_history
            .entries_by_host
            .values()
            .flat_map(|list| list.iter().map(|s| s.agent))
            .collect();
        HistoryAgent::ALL
            .into_iter()
            .filter(|a| present.contains(a))
            .collect()
    }

    /// Reopens a historical session where it ran, or jumps straight to it if it is already open.
    pub fn reopen_history_session(&mut self, host_id: &str, entry: &HistorySession) {
        self.session_history.open = false;

        let (open_sid, _, _) = self.match_loom_session(host_id, entry);
        if let Some(sid) = open_sid
            && let Some(sess) = self.session(&sid).cloned()
        {
            self.open_workstream(&sess.workstream_id, Some(&sess.id));
            self.focus_terminal = true;
            return;
        }

        let resolved_host = self
            .host(host_id)
            .cloned()
            .unwrap_or_else(local_host);
        let effective_cwd = if !entry.dir.trim().is_empty() {
            entry.dir.trim().to_string()
        } else {
            self.default_cwd_for_host(&resolved_host.id)
                .unwrap_or_else(|| "~".into())
        };

        let ws_cwd = match effective_cwd.split_once("/.loom-worktrees/") {
            Some((repo_root, _)) if !repo_root.is_empty() => repo_root.to_string(),
            _ => effective_cwd.clone(),
        };
        if let Some(server_key) = host_server_key(host_id).map(str::to_string) {
            self.reopen_remote_history(server_key, entry, effective_cwd, ws_cwd);
            return;
        }

        let now = Utc::now().timestamp();
        let target_ws_id = self
            .find_target_workstream_for_history(&resolved_host.id, &effective_cwd)
            .unwrap_or_else(|| {
                let ws = Workstream {
                    id: format!("u-{}", uuid::Uuid::new_v4()),
                    title: workstream_title_for_dir(&effective_cwd, &entry.title),
                    ticket_id: None,
                    default_host_id: resolved_host.id.clone(),
                    default_cwd: ws_cwd,
                    status: WorkstreamStatus::Active,
                    muted: false,
                    details: String::new(),
                    profile_id: self.active_profile_id.clone(),
                    created_at: now,
                    updated_at: now,
                };
                if let Err(e) = self.store.upsert_workstream(&ws) {
                    self.status_banner = Some(format!("Could not create workstream: {e:#}"));
                }
                ws.id
            });

        let sid = format!("s-{}", uuid::Uuid::new_v4());
        let sess = Session {
            id: sid.clone(),
            workstream_id: target_ws_id.clone(),
            host_id: resolved_host.id.clone(),
            title: truncate_title(&entry.title, 40),
            status: SessionStatus::Ready,
            rex_session_id: None,
            rex_block_id: None,
            cwd: effective_cwd,
            worktree_path: None,
            archived_at: None,
            agent_session: None,
            muted: false,
            created_at: now,
            updated_at: now,
        };
        if let Err(e) = self.store.upsert_session(&sess) {
            self.status_banner = Some(format!("Could not reopen session: {e:#}"));
            return;
        }
        if let Some(ws) = self.workstream(&target_ws_id).cloned() {
            let _ = self.store.upsert_workstream(&Workstream {
                updated_at: now,
                ..ws
            });
        }

        self.session_history.reopened_sessions.insert(
            (resolved_host.id.clone(), entry.agent, entry.id.clone()),
            sid.clone(),
        );
        self.reload();
        self.open_workstream(&target_ws_id, Some(&sid));
        self.launch_session_with_command(sess, entry.resume_argv());
    }

    /// Reopens a session from a server's history on that server, in a matching
    /// workstream there or a new one.
    fn reopen_remote_history(
        &mut self,
        server_key: String,
        entry: &HistorySession,
        cwd: String,
        ws_cwd: String,
    ) {
        let host_id = server_host_id(&server_key);
        let existing = self
            .find_target_workstream_for_history(&host_id, &cwd)
            .filter(|w| self.workstream_server.get(w) == Some(&server_key));
        let new_workstream = WorkstreamCreateParams {
            title: workstream_title_for_dir(&cwd, &entry.title),
            host_id: None,
            cwd: ws_cwd,
            details: None,
            profile_id: None,
        };
        let command = entry.resume_argv();
        #[cfg(test)]
        {
            self.last_launched_argv = Some(command.clone());
        }
        let title = truncate_title(&entry.title, 40);
        let launch = self.launches_sessions();
        let pool = self.pool.clone();
        let waiting = format!("Reopening \"{title}\" on {}…", self.host_label(&host_id));
        self.status_banner = Some(waiting.clone());
        let key = (host_id, entry.agent, entry.id.clone());
        let work = async move {
            let workstream_id = match existing {
                Some(id) => id,
                None => {
                    let ws: WorkstreamView =
                        pool.call(&server_key, "workstream.create", &new_workstream).await?;
                    ws.id
                }
            };
            let params = SessionCreateParams {
                workstream_id,
                title: Some(title),
                host_id: None,
                cwd: Some(cwd),
                use_worktree: false,
                command,
                launch,
            };
            pool.call(&server_key, "session.create", &params).await
        };
        self.remote_task(work, "Could not reopen session", move |app, value| {
            if app.status_banner.as_deref() == Some(waiting.as_str()) {
                app.status_banner = None;
            }
            let Ok(sess) = serde_json::from_value::<SessionView>(value) else { return };
            app.session_history.reopened_sessions.insert(key, sess.id.clone());
            app.open_workstream(&sess.workstream_id, Some(&sess.id));
            app.focus_terminal = true;
        });
    }

    fn find_target_workstream_for_history(&self, host_id: &str, cwd: &str) -> Option<String> {
        let matches_ws = |ws: &Workstream| {
            (ws.default_host_id == host_id && dirs_related(&ws.default_cwd, cwd))
                || self.sessions.iter().any(|s| {
                    s.workstream_id == ws.id
                        && s.host_id == host_id
                        && (dirs_related(&s.cwd, cwd)
                            || s.worktree_path
                                .as_deref()
                                .is_some_and(|wt| dirs_related(wt, cwd)))
                })
        };

        if let Some(open_id) = self.open_workstream_id.as_deref()
            && let Some(ws) = self.workstream(open_id)
            && ws.status == WorkstreamStatus::Active
            && matches_ws(ws)
        {
            return Some(ws.id.clone());
        }

        let active = self.active_workstreams();
        if let Some(exact) = active.iter().find(|ws| {
            ws.default_host_id == host_id
                && ws.default_cwd.trim_end_matches('/') == cwd.trim_end_matches('/')
        }) {
            return Some(exact.id.clone());
        }
        active.into_iter().find(matches_ws).map(|ws| ws.id)
    }

    // ---- workstreams ----

    pub fn open_new_workstream(&mut self, ticket_id: Option<String>) {
        if let Some(tid) = &ticket_id
            && let Some(u) = self.workstream_for_ticket(tid) {
                let uid = u.id.clone();
                self.open_workstream(&uid, None);
                return;
            }
        let host_id = "local".to_string();
        self.new_workstream = NewWorkstreamForm {
            open: true,
            ticket_query: String::new(),
            title: ticket_id
                .as_deref()
                .and_then(|t| self.ticket(t))
                .map(|t| t.title.clone())
                .unwrap_or_default(),
            ticket_id,
            cwd: self.default_cwd_for_host(&host_id).unwrap_or_default(),
            host_id,
            details: String::new(),
            creating: false,
        };
    }

    /// Changes the new-workstream host and re-derives the directory. A path from
    /// this machine means nothing on a remote server, so there it falls back to
    /// the last directory used on that server, or blank.
    pub fn set_new_workstream_host(&mut self, host_id: String) {
        if host_id == self.new_workstream.host_id {
            return;
        }
        if let Some(root) = self.default_cwd_for_host(&host_id) {
            self.new_workstream.cwd = root;
        } else if host_server_key(&host_id).is_some() {
            self.new_workstream.cwd = self.recent_dirs(&host_id).into_iter().next().unwrap_or_default();
        }
        self.new_workstream.host_id = host_id;
    }

    pub fn create_workstream_from_form(&mut self) {
        let form = &self.new_workstream;
        if form.creating {
            return;
        }
        if let Some(tid) = &form.ticket_id
            && let Some(u) = self.workstream_for_ticket(tid) {
                let uid = u.id.clone();
                self.new_workstream.open = false;
                self.open_workstream(&uid, None);
                return;
            }
        let cwd = form.cwd.trim().to_string();
        if cwd.is_empty() {
            self.status_banner = Some("Set a working directory for the workstream.".into());
            return;
        }
        let title = match form.title.trim() {
            "" => form
                .ticket_id
                .as_deref()
                .and_then(|t| self.ticket(t))
                .map(|t| t.title.clone())
                .unwrap_or_else(|| "Untitled workstream".into()),
            t => t.to_string(),
        };
        if let Some(server_key) = host_server_key(&form.host_id).map(str::to_string) {
            let params = WorkstreamCreateParams {
                title,
                host_id: None,
                cwd,
                details: Some(form.details.trim().to_string()),
                profile_id: None,
            };
            let ticket_id = form.ticket_id.clone();
            self.create_remote_workstream(server_key, params, ticket_id);
            return;
        }
        let now = Utc::now().timestamp();
        let workstream = Workstream {
            id: format!("u-{}", uuid::Uuid::new_v4()),
            title,
            ticket_id: form.ticket_id.clone(),
            default_host_id: form.host_id.clone(),
            default_cwd: cwd,
            status: WorkstreamStatus::Active,
            muted: false,
            details: form.details.trim().to_string(),
            profile_id: self.active_profile_id.clone(),
            created_at: now,
            updated_at: now,
        };
        match self.store.upsert_workstream(&workstream) {
            Ok(()) => {
                self.new_workstream.open = false;
                self.reload();
                self.open_workstream(&workstream.id, None);
                self.open_add_session(&workstream.id);
            }
            Err(e) => self.status_banner = Some(format!("Could not create workstream: {e:#}")),
        }
    }

    /// Creates a workstream on a paired server, which owns it and its sessions.
    fn create_remote_workstream(
        &mut self,
        server_key: String,
        params: WorkstreamCreateParams,
        ticket_id: Option<String>,
    ) {
        self.new_workstream.creating = true;
        let pool = self.pool.clone();
        let ui_tx = self.ui_tx.clone();
        let ctx = self.egui_ctx.clone();
        self.runtime.spawn(async move {
            let created: anyhow::Result<WorkstreamView> =
                pool.call(&server_key, "workstream.create", &params).await;
            let result = match created {
                Ok(ws) => {
                    let mut warning = None;
                    if let Some(ticket) = ticket_id {
                        let attached: anyhow::Result<WorkstreamView> = pool
                            .call(
                                &server_key,
                                "workstream.set_ticket",
                                &WorkstreamTicketParams {
                                    workstream_id: ws.id.clone(),
                                    ticket: Some(ticket),
                                },
                            )
                            .await;
                        warning = attached
                            .err()
                            .map(|e| format!("Created the workstream, but could not attach its ticket: {e:#}"));
                    }
                    Ok(RemoteCreated {
                        workstream_id: ws.id,
                        session_id: None,
                        snapshot: Box::new(fetch_remote_snapshot(&pool).await),
                        warning,
                    })
                }
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = ui_tx.send(UiEvent::RemoteWorkstreamCreated(result)).await;
            ctx.request_repaint();
        });
    }

    fn finish_remote_workstream(&mut self, result: Result<RemoteCreated, String>) {
        // False when the form was closed while waiting: don't pull the user back in.
        let waiting = std::mem::take(&mut self.new_workstream.creating) && self.new_workstream.open;
        match result {
            Ok(created) => {
                self.apply_remote_snapshot(*created.snapshot);
                self.reload();
                if created.warning.is_some() {
                    self.status_banner = created.warning;
                }
                if waiting {
                    self.new_workstream.open = false;
                    self.open_workstream(&created.workstream_id, None);
                    self.open_add_session(&created.workstream_id);
                }
            }
            Err(e) => self.status_banner = Some(format!("Could not create workstream: {e}")),
        }
    }

    pub fn attach_ticket(&mut self, workstream_id: &str, ticket_id: &str) {
        if let Some(server_key) = self.workstream_server_key(workstream_id) {
            let wid = workstream_id.to_string();
            self.remote_action(
                server_key,
                "workstream.set_ticket",
                WorkstreamTicketParams {
                    workstream_id: wid.clone(),
                    ticket: Some(ticket_id.to_string()),
                },
                "Could not attach ticket",
                move |app, _| {
                    if app.attach_form.workstream_id == wid {
                        app.attach_form.open = false;
                    }
                },
            );
            return;
        }
        let now = Utc::now().timestamp();
        match self.store.set_workstream_ticket(workstream_id, Some(ticket_id), now) {
            Ok(()) => self.attach_form.open = false,
            Err(e) => self.status_banner = Some(format!("Could not attach ticket: {e:#}")),
        }
        self.reload();
    }

    pub fn detach_ticket(&mut self, workstream_id: &str) {
        if let Some(server_key) = self.workstream_server_key(workstream_id) {
            self.remote_action(
                server_key,
                "workstream.set_ticket",
                WorkstreamTicketParams {
                    workstream_id: workstream_id.to_string(),
                    ticket: None,
                },
                "Could not detach ticket",
                |_, _| {},
            );
            return;
        }
        let now = Utc::now().timestamp();
        if let Err(e) = self.store.set_workstream_ticket(workstream_id, None, now) {
            self.status_banner = Some(format!("Could not detach ticket: {e:#}"));
        }
        self.reload();
    }

    pub fn unarchive_workstream(&mut self, workstream_id: &str) {
        if let Some(server_key) = self.workstream_server_key(workstream_id) {
            self.remote_action(
                server_key,
                "workstream.unarchive",
                WorkstreamGetParams { workstream_id: workstream_id.to_string() },
                "Could not unarchive workstream",
                |_, _| {},
            );
            return;
        }
        let now = Utc::now().timestamp();
        let _ = self.store.set_workstream_status(workstream_id, WorkstreamStatus::Active, now);
        self.reload();
    }

    pub fn open_edit_workstream(&mut self, workstream_id: &str) {
        let Some(w) = self.workstream(workstream_id).cloned() else {
            return;
        };
        self.edit_workstream = EditWorkstreamForm {
            open: true,
            workstream_id: w.id,
            title: w.title,
            host_id: w.default_host_id,
            cwd: w.default_cwd,
            details: w.details,
            profile_id: w.profile_id,
            muted: w.muted,
        };
    }

    /// Changes the edit form's host, re-deriving the directory: the saved one
    /// when returning to the saved host, else the host's default.
    pub fn set_edit_workstream_host(&mut self, host_id: String) {
        let saved = self.workstream(&self.edit_workstream.workstream_id).cloned();
        match saved {
            Some(w) if w.default_host_id == host_id => self.edit_workstream.cwd = w.default_cwd,
            _ => {
                if let Some(root) = self.default_cwd_for_host(&host_id) {
                    self.edit_workstream.cwd = root;
                }
            }
        }
        self.edit_workstream.host_id = host_id;
    }

    pub fn save_edit_workstream(&mut self) {
        let form = &self.edit_workstream;
        let (title, cwd) = (form.title.trim().to_string(), form.cwd.trim().to_string());
        if title.is_empty() || cwd.is_empty() {
            return;
        }
        let Some(mut w) = self.workstream(&form.workstream_id).cloned() else {
            self.edit_workstream.open = false;
            return;
        };
        if let Some(server_key) = self.workstream_server_key(&w.id) {
            let params = WorkstreamUpdateParams {
                workstream_id: w.id.clone(),
                title: Some(title.clone()),
                host_id: None,
                cwd: Some(cwd),
                muted: Some(form.muted),
                details: Some(form.details.trim().to_string()),
                profile_id: None,
            };
            self.remote_action(
                server_key,
                "workstream.update",
                params,
                "Could not save workstream",
                move |app, _| {
                    if app.edit_workstream.workstream_id == w.id {
                        app.edit_workstream.open = false;
                    }
                    app.status_banner = Some(format!("Saved \"{title}\"."));
                },
            );
            return;
        }
        w.title = title;
        w.default_host_id = form.host_id.clone();
        w.default_cwd = cwd;
        w.details = form.details.trim().to_string();
        if !form.profile_id.is_empty() {
            w.profile_id = form.profile_id.clone();
        }
        w.updated_at = Utc::now().timestamp();
        let muted = form.muted;
        let saved = self
            .store
            .upsert_workstream(&w)
            .and_then(|()| self.store.set_workstream_muted(&w.id, muted));
        match saved {
            Ok(()) => {
                self.edit_workstream.open = false;
                self.status_banner = Some(format!("Saved \"{}\".", w.title));
            }
            Err(e) => self.status_banner = Some(format!("Could not save workstream: {e:#}")),
        }
        self.reload();
    }

    /// Stops a workstream's sessions and deletes it with its sessions and
    /// links. Worktrees are left on disk.
    pub fn delete_workstream(&mut self, workstream_id: &str) {
        let Some(w) = self.workstream(workstream_id).cloned() else {
            return;
        };
        let sessions = self.workstream_sessions(workstream_id);
        if let Some(server_key) = self.workstream_server_key(workstream_id) {
            self.remote_action(
                server_key,
                "workstream.delete",
                WorkstreamGetParams { workstream_id: w.id.clone() },
                "Could not delete workstream",
                move |app, _| app.after_workstream_deleted(&w, &sessions),
            );
            return;
        }
        for s in &sessions {
            if s.status.is_running() || self.manager.terminal(&s.id).is_some() {
                self.stop_session(&s.id);
            }
        }
        if let Err(e) = self.store.delete_workstream(workstream_id) {
            self.status_banner = Some(format!("Could not delete workstream: {e:#}"));
            return;
        }
        self.after_workstream_deleted(&w, &sessions);
    }

    fn after_workstream_deleted(&mut self, w: &Workstream, sessions: &[Session]) {
        if self.open_workstream_id.as_deref() == Some(w.id.as_str()) {
            self.close_workstream();
        }
        let gone = |id: &str| id == w.id || sessions.iter().any(|s| s.id == id);
        if matches!(&self.graph_selection, GraphSelection::Workstream(id) | GraphSelection::Session(id) if gone(id)) {
            self.graph_selection = GraphSelection::None;
        }
        self.reload();
        let left = sessions.iter().filter(|s| s.worktree_path.is_some()).count();
        self.status_banner = Some(if left == 0 {
            format!("Deleted \"{}\".", w.title)
        } else {
            format!("Deleted \"{}\". {left} worktree(s) were left on disk.", w.title)
        });
    }

    pub fn toggle_workstream_muted(&mut self, workstream_id: &str) {
        let Some(muted) = self.workstream(workstream_id).map(|w| w.muted) else {
            return;
        };
        if let Some(server_key) = self.workstream_server_key(workstream_id) {
            self.remote_action(
                server_key,
                "workstream.update",
                WorkstreamUpdateParams {
                    workstream_id: workstream_id.to_string(),
                    muted: Some(!muted),
                    ..Default::default()
                },
                "Could not change notifications",
                |_, _| {},
            );
            return;
        }
        if let Err(e) = self.store.set_workstream_muted(workstream_id, !muted) {
            self.status_banner = Some(format!("Could not change notifications: {e:#}"));
        }
        self.reload();
    }

    // ---- links ----

    /// Links are stored with the workstreams they join, so both ends have to
    /// live on the same machine.
    pub fn can_link(&self, a: &str, b: &str) -> bool {
        self.workstream_server.get(a) == self.workstream_server.get(b)
    }

    pub fn open_link_form(&mut self, workstream_id: &str, target: Option<String>) {
        if target.as_deref().is_some_and(|t| !self.can_link(workstream_id, t)) {
            self.status_banner = Some("Workstreams on different machines can't be linked.".into());
            return;
        }
        let kind = target
            .as_deref()
            .and_then(|t| self.existing_link(workstream_id, t))
            .unwrap_or(LinkChoice::Related);
        self.link_form = LinkWorkstreamForm {
            open: true,
            workstream_id: workstream_id.to_string(),
            target_id: target,
            kind,
        };
    }

    fn existing_link(&self, workstream_id: &str, other: &str) -> Option<LinkChoice> {
        self.workstream_links.iter().find_map(|l| {
            match (l.from_workstream_id == workstream_id, l.to_workstream_id == workstream_id) {
                (true, false) if l.to_workstream_id == other => Some(match l.kind {
                    WorkstreamLinkKind::Related => LinkChoice::Related,
                    WorkstreamLinkKind::Blocks => LinkChoice::Blocks,
                }),
                (false, true) if l.from_workstream_id == other => Some(match l.kind {
                    WorkstreamLinkKind::Related => LinkChoice::Related,
                    WorkstreamLinkKind::Blocks => LinkChoice::BlockedBy,
                }),
                _ => None,
            }
        })
    }

    pub fn save_link_form(&mut self) {
        let Some(target) = self.link_form.target_id.clone() else {
            return;
        };
        let this = self.link_form.workstream_id.clone();
        let (from, to, kind) = match self.link_form.kind {
            LinkChoice::Related => (this, target, WorkstreamLinkKind::Related),
            LinkChoice::Blocks => (this, target, WorkstreamLinkKind::Blocks),
            LinkChoice::BlockedBy => (target, this, WorkstreamLinkKind::Blocks),
        };
        if let Some(server_key) = self.workstream_server_key(&from) {
            let this = self.link_form.workstream_id.clone();
            self.remote_action(
                server_key,
                "workstream.link",
                WorkstreamLinkParams {
                    from_workstream_id: from,
                    to_workstream_id: to,
                    kind,
                },
                "Could not link workstreams",
                move |app, _| {
                    if app.link_form.workstream_id == this {
                        app.link_form.open = false;
                    }
                },
            );
            return;
        }
        match self.store.upsert_workstream_link(&WorkstreamLink {
            from_workstream_id: from,
            to_workstream_id: to,
            kind,
        }) {
            Ok(()) => self.link_form.open = false,
            Err(e) => self.status_banner = Some(format!("Could not link workstreams: {e:#}")),
        }
        self.reload();
    }

    pub fn remove_link(&mut self, from: &str, to: &str) {
        if let Some(server_key) = self.workstream_server_key(from) {
            self.remote_action(
                server_key,
                "workstream.unlink",
                WorkstreamUnlinkParams {
                    workstream_id: from.to_string(),
                    other_workstream_id: to.to_string(),
                },
                "Could not remove link",
                |_, _| {},
            );
            return;
        }
        let _ = self.store.remove_workstream_link(from, to);
        self.reload();
    }

    // ---- sessions ----

    pub fn open_add_session(&mut self, workstream_id: &str) {
        let Some(workstream) = self.workstream(workstream_id).cloned() else {
            return;
        };
        self.add_session = AddSessionForm {
            open: true,
            workstream_id: workstream.id.clone(),
            host_id: workstream.default_host_id.clone(),
            cwd: workstream.default_cwd.clone(),
            ..AddSessionForm::default()
        };
        self.probe_worktree_default();
    }

    /// Changes the add-session host, re-deriving cwd: the workstream default when
    /// returning to the workstream's host, else the host's `default_repo_root`.
    pub fn set_add_session_host(&mut self, host_id: String) {
        let Some(workstream) = self.workstream(&self.add_session.workstream_id).cloned() else {
            return;
        };
        if host_id == workstream.default_host_id {
            self.add_session.cwd = workstream.default_cwd.clone();
        } else if let Some(root) = self.host(&host_id).and_then(|h| h.default_repo_root.clone()) {
            self.add_session.cwd = root;
        }
        self.add_session.host_id = host_id;
        self.probe_worktree_default();
    }

    /// Defaults "isolate in worktree" on when the local cwd is a git repo.
    /// Remote hosts keep whatever the user chose.
    pub fn probe_worktree_default(&mut self) {
        let key = (self.add_session.host_id.clone(), self.add_session.cwd.clone());
        if self.add_session.worktree_probe.as_ref() == Some(&key) {
            return;
        }
        if self.host(&key.0).map(|h| h.kind) == Some(HostKind::Local) {
            self.add_session.use_worktree = Path::new(key.1.trim()).join(".git").exists();
        }
        self.add_session.worktree_probe = Some(key);
    }

    /// Hosts a workstream's sessions can run on: sessions live on the server
    /// that owns the workstream.
    pub fn session_hosts(&self, workstream: &Workstream) -> Vec<Host> {
        let server = host_server_key(&workstream.default_host_id);
        self.hosts
            .iter()
            .filter(|h| host_server_key(&h.id) == server)
            .cloned()
            .collect()
    }

    pub fn create_session_from_form(&mut self) {
        if self.add_session.creating {
            return;
        }
        let Some(workstream) = self.workstream(&self.add_session.workstream_id).cloned() else {
            self.status_banner = Some("Workstream no longer exists.".into());
            return;
        };
        let form = &self.add_session;
        let cwd = form.cwd.trim().to_string();
        if cwd.is_empty() {
            self.status_banner = Some("Set a working directory for the session.".into());
            return;
        }
        let title = match form.title.trim() {
            "" => format!("Session {}", self.workstream_sessions(&workstream.id).len() + 1),
            t => t.to_string(),
        };
        if let Some(server_key) = self.workstream_server.get(&workstream.id).cloned() {
            let params = SessionCreateParams {
                workstream_id: workstream.id,
                title: Some(title),
                host_id: None,
                cwd: Some(cwd),
                use_worktree: form.use_worktree,
                command: Vec::new(),
                launch: self.launches_sessions(),
            };
            self.create_remote_session(server_key, params);
            return;
        }
        let host = self
            .host(&form.host_id)
            .cloned()
            .unwrap_or_else(local_host);
        let now = Utc::now().timestamp();
        let sid = format!("s-{}", uuid::Uuid::new_v4());

        let worktree_path = if form.use_worktree {
            match create_session_worktree(&host, &cwd, &workstream, &sid) {
                Ok(wt) => Some(wt.path),
                Err(err) => {
                    self.status_banner = Some(format!("Worktree skipped: {err:#}"));
                    None
                }
            }
        } else {
            None
        };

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
        if let Err(e) = self.store.upsert_session(&sess) {
            self.status_banner = Some(format!("Could not create session: {e:#}"));
            return;
        }
        let _ = self.store.upsert_workstream(&Workstream {
            updated_at: now,
            ..workstream.clone()
        });
        self.add_session.open = false;
        self.add_session.title.clear();
        self.reload();
        self.open_workstream(&workstream.id, Some(&sid));
        self.launch_session_obj(sess);
    }

    fn launches_sessions(&self) -> bool {
        #[cfg(test)]
        if self.skip_launch {
            return false;
        }
        true
    }

    /// Creates and launches a session on the server that owns its workstream.
    fn create_remote_session(&mut self, server_key: String, params: SessionCreateParams) {
        self.add_session.creating = true;
        let pool = self.pool.clone();
        let ui_tx = self.ui_tx.clone();
        let ctx = self.egui_ctx.clone();
        self.runtime.spawn(async move {
            let created: anyhow::Result<SessionView> =
                pool.call(&server_key, "session.create", &params).await;
            let result = match created {
                Ok(s) => Ok(RemoteCreated {
                    workstream_id: s.workstream_id,
                    session_id: Some(s.id),
                    snapshot: Box::new(fetch_remote_snapshot(&pool).await),
                    warning: None,
                }),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = ui_tx.send(UiEvent::RemoteSessionCreated(result)).await;
            ctx.request_repaint();
        });
    }

    fn finish_remote_session(&mut self, result: Result<RemoteCreated, String>) {
        let waiting = std::mem::take(&mut self.add_session.creating) && self.add_session.open;
        match result {
            Ok(created) => {
                self.apply_remote_snapshot(*created.snapshot);
                self.reload();
                if waiting {
                    self.add_session.open = false;
                    self.add_session.title.clear();
                    self.open_workstream(&created.workstream_id, created.session_id.as_deref());
                    self.focus_terminal = true;
                }
            }
            Err(e) => self.status_banner = Some(format!("Could not create session: {e}")),
        }
    }

    pub fn launch_session(&mut self, sid: &str) {
        if let Some(server_key) = self.session_server.get(sid).cloned() {
            let pool = self.pool.clone();
            let sid_owned = sid.to_string();
            let ui_tx = self.ui_tx.clone();
            let ctx = self.egui_ctx.clone();
            self.focus_terminal = true;
            self.runtime.spawn(async move {
                let res: anyhow::Result<serde_json::Value> = pool
                    .call(
                        &server_key,
                        "session.launch",
                        &SessionLaunchParams {
                            session_id: sid_owned.clone(),
                            command: Vec::new(),
                        },
                    )
                    .await;
                if let Err(e) = res {
                    let _ = ui_tx
                        .send(UiEvent::Banner(format!("Could not launch remote session: {e:#}")))
                        .await;
                } else {
                    let _: anyhow::Result<serde_json::Value> = pool
                        .call(
                            &server_key,
                            "terminal.stream.subscribe",
                            &serde_json::json!({"session_id": sid_owned}),
                        )
                        .await;
                }
                let snap = fetch_remote_snapshot(&pool).await;
                let _ = ui_tx.send(UiEvent::RemoteSynced(Box::new(snap))).await;
                ctx.request_repaint();
            });
            return;
        }
        if let Some(sess) = self.session(sid).cloned() {
            self.launch_session_obj(sess);
        }
    }

    pub fn launch_session_obj(&mut self, sess: Session) {
        self.launch_session_with_command(sess, Vec::new());
    }

    pub fn launch_session_with_command(&mut self, sess: Session, argv: Vec<String>) {
        #[cfg(test)]
        {
            self.last_launched_argv = Some(argv.clone());
            if self.skip_launch {
                return;
            }
        }
        let host = self
            .host(&sess.host_id)
            .cloned()
            .unwrap_or_else(local_host);
        let mgr = self.manager.clone();
        self.focus_terminal = true;
        self.runtime.spawn(async move {
            let _ = mgr.launch_with_command(&sess, &host, argv).await;
        });
    }

    pub fn stop_session(&mut self, sid: &str) {
        if let Some(server_key) = self.session_server.get(sid).cloned() {
            let pool = self.pool.clone();
            let sid_owned = sid.to_string();
            let ui_tx = self.ui_tx.clone();
            let ctx = self.egui_ctx.clone();
            self.runtime.spawn(async move {
                let _: anyhow::Result<serde_json::Value> = pool
                    .call(
                        &server_key,
                        "session.stop",
                        &SessionIdParams {
                            session_id: sid_owned,
                        },
                    )
                    .await;
                let snap = fetch_remote_snapshot(&pool).await;
                let _ = ui_tx.send(UiEvent::RemoteSynced(Box::new(snap))).await;
                ctx.request_repaint();
            });
            return;
        }
        let Some(sess) = self.session(sid).cloned() else {
            return;
        };
        let host = self.host(&sess.host_id).cloned().unwrap_or_else(local_host);
        let mgr = self.manager.clone();
        self.runtime.spawn(async move {
            mgr.stop(&sess, &host).await;
        });
    }

    pub fn reattach_session(&mut self, sid: &str) {
        let Some(sess) = self.session(sid).cloned() else {
            return;
        };
        let host = self.host(&sess.host_id).cloned().unwrap_or_else(local_host);
        let mgr = self.manager.clone();
        self.runtime.spawn(async move {
            mgr.reattach(&sess, &host).await;
        });
    }

    /// Where pastes into a session have to go, or `None` if it no longer exists.
    fn paste_target(&self, sid: &str) -> Option<PasteTarget> {
        let sess = self.session(sid)?;
        Some(match self.session_server.get(sid) {
            Some(key) => PasteTarget::Server {
                pool: self.pool.clone(),
                key: key.clone(),
                name: self.host_label(&sess.host_id),
            },
            None => PasteTarget::Local(self.manager.clone()),
        })
    }

    /// Delivers already-decoded image bytes (e.g. from an HTML data-URI paste)
    /// to the session as a temporary file path.
    pub fn paste_image_bytes(
        &self,
        sid: &str,
        mode: loom_term::TerminalMode,
        bytes: Vec<u8>,
        ext: &'static str,
        ctx: egui::Context,
    ) {
        let Some(target) = self.paste_target(sid) else {
            return;
        };
        let tx = self.ui_tx.clone();
        let sid = sid.to_string();
        self.runtime.spawn(async move {
            crate::clipboard::deliver_bytes_to_session(
                target, sid, mode, bytes, ext, tx, ctx,
            )
            .await;
        });
    }

    /// Reads an image from the system clipboard and delivers its path to the
    /// session (or falls back to `^V` when the clipboard has no image).
    pub fn paste_clipboard_image(
        &self,
        sid: &str,
        mode: loom_term::TerminalMode,
        modifiers: egui::Modifiers,
        ctx: egui::Context,
    ) {
        let Some(target) = self.paste_target(sid) else {
            return;
        };
        let tx = self.ui_tx.clone();
        let sid = sid.to_string();
        self.runtime.spawn(async move {
            let img = tokio::task::spawn_blocking(crate::clipboard::read_clipboard_image)
                .await
                .ok()
                .flatten();
            if let Some((bytes, ext)) = img {
                crate::clipboard::deliver_bytes_to_session(
                    target, sid, mode, bytes, ext, tx, ctx,
                )
                .await;
            } else if cfg!(not(any(target_os = "ios", target_os = "macos"))) && !modifiers.shift {
                let _ = target.write(&sid, vec![0x16]).await;
            }
        });
    }

    /// Pastes dropped files into a running session, copying them over first if it runs on another machine.
    pub fn drop_files_into_session(
        &self,
        sid: &str,
        mode: loom_term::TerminalMode,
        files: Vec<egui::DroppedFileHandle>,
        ctx: egui::Context,
    ) {
        let Some(target) = self.paste_target(sid) else {
            return;
        };
        for file in files {
            let target = target.clone();
            let tx = self.ui_tx.clone();
            let sid = sid.to_string();
            let ctx = ctx.clone();
            let path = file.path().to_path_buf();
            if !path.as_os_str().is_empty() {
                self.runtime.spawn(async move {
                    crate::clipboard::deliver_file_to_session(
                        target, sid, mode, path, tx, ctx,
                    )
                    .await;
                });
            } else if let Ok(bytes) = file.bytes() {
                self.runtime.spawn(async move {
                    crate::clipboard::deliver_bytes_to_session(
                        target,
                        sid,
                        mode,
                        bytes,
                        "png",
                        tx,
                        ctx,
                    )
                    .await;
                });
            }
        }
    }

    /// Reconnects to the sessions that were running when Loom last closed.
    pub fn reattach_running_sessions(&self) {
        let targets: Vec<(Session, Host)> = self
            .store
            .list_sessions(None)
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.status.is_running())
            .map(|s| {
                let host = self.host(&s.host_id).cloned().unwrap_or_else(local_host);
                (s, host)
            })
            .collect();
        for (sess, host) in targets {
            let mgr = self.manager.clone();
            self.runtime.spawn(async move {
                mgr.reattach(&sess, &host).await;
            });
        }
    }

    /// Moves the selection off a session that just left the rail, unless the
    /// user has already selected something else.
    fn after_session_hidden(&mut self, sid: &str, next: Option<String>) {
        if self.graph_selection == GraphSelection::Session(sid.to_string()) {
            self.graph_selection = GraphSelection::None;
        }
        if self.selected_session_id.as_deref().is_some_and(|s| s != sid) {
            return;
        }
        self.selected_session_id = None;
        if let Some(next) = next
            && self
                .session(&next)
                .is_some_and(|s| self.open_workstream_id.as_deref() == Some(s.workstream_id.as_str()))
        {
            self.select_session(&next);
        }
    }

    pub fn delete_session(&mut self, sid: &str) {
        if let Some(server_key) = self.session_server.get(sid).cloned() {
            let next = self.selection_after_hiding(sid);
            let sid = sid.to_string();
            self.remote_action(
                server_key,
                "session.delete",
                SessionIdParams { session_id: sid.clone() },
                "Could not delete session",
                move |app, _| app.after_session_hidden(&sid, next),
            );
            return;
        }
        if self.session(sid).is_some_and(|s| {
            s.status.is_running() || s.rex_session_id.is_some()
        }) || self.manager.terminal(sid).is_some()
        {
            self.stop_session(sid);
        }
        let next_selection = self.selection_after_hiding(sid);
        let _ = self.store.delete_session(sid);
        if self.selected_session_id.as_deref() == Some(sid) {
            self.selected_session_id = None;
        }
        if self.graph_selection == GraphSelection::Session(sid.to_string()) {
            self.graph_selection = GraphSelection::None;
        }
        self.reload();
        if let Some(next_sid) = next_selection
            && self.session(&next_sid).is_some()
        {
            self.select_session(&next_sid);
        }
    }

    /// When `sid` is the selected session in the open workstream and is about to
    /// leave the visible rail, the visible sibling that should take its place.
    fn selection_after_hiding(&self, sid: &str) -> Option<String> {
        let wid = self.session(sid)?.workstream_id.clone();
        if self.open_workstream_id.as_deref() != Some(wid.as_str())
            || self.selected_session_id.as_deref() != Some(sid)
        {
            return None;
        }
        let list = self.visible_workstream_sessions(&wid);
        let idx = list.iter().position(|s| s.id == sid).unwrap_or(list.len());
        let rest: Vec<_> = list.into_iter().filter(|s| s.id != sid).collect();
        if rest.is_empty() {
            None
        } else {
            Some(rest[idx.min(rest.len() - 1)].id.clone())
        }
    }

    /// Requests archiving a session from the rail: idle sessions archive right
    /// away, running ones ask for confirmation first since they get stopped.
    pub fn request_archive_session(&mut self, sid: &str) {
        let running = self.session(sid).is_some_and(|s| s.status.is_running())
            || self.manager.terminal(sid).is_some();
        if running {
            self.pending_archive_session_id = Some(sid.to_string());
        } else {
            self.archive_session(sid);
        }
    }

    /// Hides a session from its workstream rail, the graph and the inbox,
    /// stopping it first if it's still running. Reversible with
    /// [`Self::restore_session`].
    pub fn archive_session(&mut self, sid: &str) {
        let Some(sess) = self.session(sid).cloned() else {
            return;
        };
        if let Some(server_key) = self.session_server.get(sid).cloned() {
            let next = self.selection_after_hiding(sid);
            let sid = sid.to_string();
            self.remote_action(
                server_key,
                "session.archive",
                SessionIdParams { session_id: sid.clone() },
                "Could not archive session",
                move |app, _| app.after_session_hidden(&sid, next),
            );
            return;
        }
        if sess.status.is_running() || self.manager.terminal(sid).is_some() {
            self.stop_session(sid);
        }
        let next_selection = self.selection_after_hiding(sid);
        if let Err(e) = self.store.set_session_archived(sid, Some(Utc::now().timestamp())) {
            self.status_banner = Some(format!("Could not archive session: {e:#}"));
            return;
        }
        if self.selected_session_id.as_deref() == Some(sid) {
            self.selected_session_id = None;
        }
        if self.graph_selection == GraphSelection::Session(sid.to_string()) {
            self.graph_selection = GraphSelection::None;
        }
        self.reload();
        if let Some(next_sid) = next_selection
            && self.session(&next_sid).is_some()
        {
            self.select_session(&next_sid);
        }
    }

    pub fn open_rename_session(&mut self, sid: &str) {
        let Some(title) = self.session(sid).map(|s| s.title.clone()) else {
            return;
        };
        self.rename_session = RenameSessionForm {
            open: true,
            session_id: sid.to_string(),
            title,
        };
    }

    pub fn save_rename_session(&mut self) {
        let title = self.rename_session.title.trim().to_string();
        if title.is_empty() {
            return;
        }
        let Some(mut sess) = self.session(&self.rename_session.session_id).cloned() else {
            self.rename_session.open = false;
            return;
        };
        if let Some(server_key) = self.session_server.get(&sess.id).cloned() {
            self.remote_action(
                server_key,
                "session.update",
                SessionUpdateParams {
                    session_id: sess.id.clone(),
                    title: Some(title),
                    muted: None,
                },
                "Could not rename session",
                move |app, _| {
                    if app.rename_session.session_id == sess.id {
                        app.rename_session.open = false;
                    }
                },
            );
            return;
        }
        sess.title = title;
        sess.updated_at = Utc::now().timestamp();
        match self.store.upsert_session(&sess) {
            Ok(()) => self.rename_session.open = false,
            Err(e) => self.status_banner = Some(format!("Could not rename session: {e:#}")),
        }
        self.reload();
    }

    pub fn toggle_session_muted(&mut self, sid: &str) {
        let Some(muted) = self.session(sid).map(|s| s.muted) else {
            return;
        };
        if let Some(server_key) = self.session_server.get(sid).cloned() {
            let pool = self.pool.clone();
            let sid_owned = sid.to_string();
            let ui_tx = self.ui_tx.clone();
            let ctx = self.egui_ctx.clone();
            self.runtime.spawn(async move {
                let _: anyhow::Result<serde_json::Value> = pool
                    .call(
                        &server_key,
                        "session.update",
                        &SessionUpdateParams {
                            session_id: sid_owned,
                            title: None,
                            muted: Some(!muted),
                        },
                    )
                    .await;
                let snap = fetch_remote_snapshot(&pool).await;
                let _ = ui_tx.send(UiEvent::RemoteSynced(Box::new(snap))).await;
                ctx.request_repaint();
            });
            return;
        }
        if let Err(e) = self.store.set_session_muted(sid, !muted) {
            self.status_banner = Some(format!("Could not change notifications: {e:#}"));
        }
        self.reload();
    }

    /// Brings an archived session back into its workstream rail and reopens
    /// it: the coding-agent session recorded for it is resumed, otherwise a
    /// blank terminal starts.
    pub fn restore_session(&mut self, sid: &str) {
        if let Some(server_key) = self.session_server.get(sid).cloned() {
            let launch = self.launches_sessions();
            let sid = sid.to_string();
            self.remote_action(
                server_key.clone(),
                "session.restore",
                SessionRestoreParams { session_id: sid.clone(), launch },
                "Could not restore session",
                move |app, _| {
                    let open = app.session(&sid).is_some_and(|s| {
                        app.open_workstream_id.as_deref() == Some(s.workstream_id.as_str())
                    });
                    if open {
                        app.select_session(&sid);
                        app.focus_terminal = launch;
                    }
                    if launch {
                        // Its earlier stream, if any, ended when it was archived.
                        app.subscribe_remote_terminal(server_key, sid);
                    }
                },
            );
            return;
        }
        if let Err(e) = self.store.set_session_archived(sid, None) {
            self.status_banner = Some(format!("Could not restore session: {e:#}"));
            return;
        }
        self.reload();
        // The store, not the UI's cached copy: the binding is written in the background.
        let Some(sess) = self.store.get_session(sid).ok().flatten() else {
            return;
        };
        if self.open_workstream_id.as_deref() == Some(sess.workstream_id.as_str()) {
            self.select_session(sid);
        }
        if sess.status.is_running() || self.manager.terminal(sid).is_some() {
            return;
        }
        let argv = sess.agent_session.as_ref().map(|a| a.resume_argv()).unwrap_or_default();
        self.launch_session_with_command(sess, argv);
    }

    // ---- tracker ----

    pub fn post_summary_to_tracker(&mut self, sid: &str) {
        let Some(sess) = self.session(sid).cloned() else {
            return;
        };
        let Some(ticket) = self
            .workstream(&sess.workstream_id)
            .and_then(|u| self.ticket_for_workstream(u))
            .cloned()
        else {
            self.status_banner = Some("This workstream has no ticket to post to.".into());
            return;
        };
        if let Some(server_key) = self.session_server.get(sid).cloned() {
            // The server has both the terminal and the tracker the ticket came from.
            self.remote_action(
                server_key,
                "session.post_summary",
                SessionIdParams { session_id: sess.id },
                "Failed to post comment",
                move |app, _| {
                    app.status_banner = Some(format!("Posted summary to {}.", ticket.external_key));
                },
            );
            return;
        }
        let text = self.manager.read_tail(&sess.id, SUMMARY_LINES);
        let body = summary_comment(&sess.title, text.as_deref());
        self.post_comment(ticket, body);
    }

    fn post_comment(&self, ticket: Ticket, body: String) {
        let store = self.store.clone();
        let cfg = TrackerSettings::load(&self.tracker_cfg_path, trackers::registry());
        let tx = self.ui_tx.clone();
        self.runtime.spawn(async move {
            let svc = TrackerSyncService::for_profile(
                store,
                trackers::registry(),
                &cfg,
                &ticket.profile_id,
            );
            let msg = match svc.post_comment(&ticket, &body).await {
                Ok(()) => format!("Posted summary to {}.", ticket.external_key),
                Err(e) => format!("Failed to post comment: {e:#}"),
            };
            let _ = tx.send(UiEvent::Banner(msg)).await;
        });
    }

    pub fn select_ticket(&mut self, ticket_id: String, force_refresh: bool) {
        self.selected_ticket_id = Some(ticket_id.clone());
        if !force_refresh && self.ticket_details_cache.contains_key(&ticket_id) {
            return;
        }
        let Some(ticket) = self.ticket(&ticket_id).cloned() else {
            return;
        };
        self.ticket_details_loading = Some(ticket_id.clone());
        if self
            .ticket_details_error
            .as_ref()
            .is_some_and(|(id, _)| id == &ticket_id)
        {
            self.ticket_details_error = None;
        }
        let store = self.store.clone();
        let cfg = TrackerSettings::load(&self.tracker_cfg_path, trackers::registry());
        let tx = self.ui_tx.clone();
        self.runtime.spawn(async move {
            let svc = TrackerSyncService::for_profile(
                store,
                trackers::registry(),
                &cfg,
                &ticket.profile_id,
            );
            let result = svc
                .fetch_ticket_details(&ticket)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx
                .send(UiEvent::TicketDetailsLoaded { ticket_id, result })
                .await;
        });
    }

    pub fn trigger_tracker_sync(&mut self) {
        let store = self.store.clone();
        let cfg = TrackerSettings::load(&self.tracker_cfg_path, trackers::registry());
        let profile_id = self.active_profile_id.clone();
        let eff = cfg.for_profile(&profile_id);
        let tx = self.ui_tx.clone();
        let provider_label = eff
            .resolved_provider(trackers::registry())
            .map(|p| p.name())
            .unwrap_or("tracker");
        self.status_banner = Some(format!("Syncing {provider_label}…"));
        self.runtime.spawn(async move {
            let svc = TrackerSyncService::for_profile(store, trackers::registry(), &cfg, profile_id);
            let msg = if !svc.is_configured() {
                "No tracker configured for this profile. Choose a platform and add credentials in Settings."
                    .to_string()
            } else {
                let name = svc.provider().map(|p| p.name()).unwrap_or("tracker");
                match svc.sync_all().await {
                    Ok(n) => format!("Synced {n} tickets from {name}."),
                    Err(e) => format!("Tracker sync failed: {e:#}"),
                }
            };
            let _ = tx.send(UiEvent::Banner(msg)).await;
        });
    }

    /// Syncs tickets on startup and then on the configured interval. Settings
    /// are re-read every cycle so changes apply without a restart.
    pub fn start_background_sync(&self) {
        let store = self.store.clone();
        let path = self.tracker_cfg_path.clone();
        let tx = self.ui_tx.clone();
        self.runtime.spawn(async move {
            loop {
                let cfg = TrackerSettings::load(&path, trackers::registry());
                let profiles = store.list_profiles().unwrap_or_default();
                let mut min_interval: Option<Duration> = None;
                for profile in &profiles {
                    let eff = cfg.for_profile(&profile.id);
                    let interval = eff.sync_interval();
                    if let Some(d) = interval {
                        min_interval = Some(min_interval.map_or(d, |cur| cur.min(d)));
                    }
                    let svc = TrackerSyncService::for_profile(
                        store.clone(),
                        trackers::registry(),
                        &cfg,
                        &profile.id,
                    );
                    if interval.is_some() && svc.is_configured() {
                        let ev = match svc.sync_all().await {
                            Ok(_) => UiEvent::Reload,
                            Err(e) => UiEvent::Banner(format!(
                                "Background tracker sync failed ({}): {e:#}",
                                profile.name
                            )),
                        };
                        let _ = tx.send(ev).await;
                    }
                }
                tokio::time::sleep(min_interval.unwrap_or(Duration::from_secs(60))).await;
            }
        });
    }

    pub fn save_tracker_settings(&mut self) {
        let opt = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let interval = match self.sync_interval_input.trim() {
            "" => None,
            s => match s.parse::<u64>() {
                Ok(n) => Some(n),
                Err(_) => {
                    self.status_banner = Some("Sync interval must be a whole number of minutes.".into());
                    return;
                }
            },
        };
        let plugins = self
            .tracker_inputs
            .iter()
            .map(|(id, inputs)| {
                let config: PluginConfig = inputs
                    .iter()
                    .filter_map(|(k, v)| opt(v).map(|v| (k.clone(), v)))
                    .collect();
                (id.clone(), config)
            })
            .filter(|(_, config)| !config.is_empty())
            .collect();
        let profile_cfg = TrackerSettings {
            active_provider: Some(
                self.active_tracker
                    .clone()
                    .unwrap_or_else(|| DISABLED_PROVIDER.to_string()),
            ),
            plugins,
            sync_interval_minutes: interval,
            profiles: BTreeMap::new(),
        };
        let mut all_cfg = TrackerSettings::load(&self.tracker_cfg_path, trackers::registry());
        all_cfg.set_for_profile(&self.active_profile_id, profile_cfg);
        match all_cfg.save(&self.tracker_cfg_path) {
            Ok(()) => {
                self.selected_ticket_id = None;
                self.tracker_project_filter = None;
                self.tracker_status_filter = None;
                self.tracker_priority_filter = None;
                self.tracker_assignee_filter = None;
                self.tracker_label_filter = None;
                let pname = self.active_profile_name().to_string();
                self.status_banner = Some(format!("Saved tracker settings for {pname}."));
            }
            Err(e) => self.status_banner = Some(format!("Failed to save settings: {e:#}")),
        }
    }

    pub fn open_add_host(&mut self) {
        self.add_host = AddHostForm {
            open: true,
            focus_name: true,
            ..Default::default()
        };
    }

    pub fn add_ssh_host(&mut self) {
        let name = self.add_host.name.trim().to_string();
        let raw_uri = self.add_host.uri.trim().to_string();
        if name.is_empty() {
            self.add_host.error = Some("Please enter a host name or alias.".into());
            return;
        }
        if raw_uri.is_empty() {
            self.add_host.error = Some("Please enter an SSH target (e.g. user@host).".into());
            return;
        }
        let uri = if raw_uri.starts_with("ssh://") {
            raw_uri
        } else {
            format!("ssh://{raw_uri}")
        };
        let repo_root = self.add_host.repo_root.trim();
        let host = Host {
            id: format!("ssh:{name}"),
            name: name.clone(),
            kind: HostKind::Ssh,
            ssh_uri: Some(uri),
            rex_enabled: true,
            default_repo_root: (!repo_root.is_empty()).then(|| repo_root.to_string()),
        };
        if let Err(e) = self.store.upsert_host(&host) {
            self.add_host.error = Some(format!("Failed to save host: {e:#}"));
            return;
        }
        self.add_host = AddHostForm::default();
        self.reload();
        self.check_rex_hosts();
        self.status_banner = Some(format!("Added SSH host '{name}'."));
    }

    pub fn remove_ssh_host(&mut self, host_id: &str) {
        if let Err(e) = self.store.delete_host(host_id) {
            self.status_banner = Some(format!("Failed to remove host: {e:#}"));
            return;
        }
        self.pending_remove_host_id = None;
        self.reload();
        self.status_banner = Some("Removed SSH host.".into());
    }

    // ---- archive ----

    /// Opens the archive dialog and inspects each session worktree in the
    /// background for uncommitted or unpushed work.
    pub fn open_archive(&mut self, workstream_id: &str) {
        if self.workstream(workstream_id).is_none() {
            return;
        }
        let targets: Vec<(Session, Host)> = self
            .workstream_sessions(workstream_id)
            .into_iter()
            .filter(|s| s.worktree_path.is_some())
            .map(|s| {
                let host = self.host(&s.host_id).cloned().unwrap_or_else(local_host);
                (s, host)
            })
            .collect();
        self.archive_form = ArchiveForm {
            workstream_id: Some(workstream_id.to_string()),
            inspecting: !targets.is_empty(),
            reports: Vec::new(),
            remove_worktrees: true,
            force: false,
        };
        if targets.is_empty() {
            return;
        }
        if let Some(server_key) = self.workstream_server_key(workstream_id) {
            self.inspect_remote_archive(server_key, workstream_id.to_string(), targets);
            return;
        }
        let tx = self.ui_tx.clone();
        let uid = workstream_id.to_string();
        self.runtime.spawn(async move {
            let reports = tokio::task::spawn_blocking(move || {
                targets
                    .into_iter()
                    .map(|(s, host)| {
                        let wt = s.worktree_path.clone().unwrap_or_default();
                        WorktreeReport {
                            state: inspect_session_worktree(&host, &wt).map_err(|e| format!("{e:#}")),
                            session_id: s.id,
                            session_title: s.title,
                            repo_cwd: s.cwd,
                            host,
                        }
                    })
                    .collect()
            })
            .await
            .unwrap_or_default();
            let _ = tx
                .send(UiEvent::ArchiveInspected {
                    workstream_id: uid,
                    reports,
                })
                .await;
        });
    }

    /// Has the server check a workstream's worktrees, which live on its disk.
    fn inspect_remote_archive(
        &self,
        server_key: String,
        workstream_id: String,
        targets: Vec<(Session, Host)>,
    ) {
        let pool = self.pool.clone();
        let tx = self.ui_tx.clone();
        let ctx = self.egui_ctx.clone();
        self.runtime.spawn(async move {
            let res: anyhow::Result<Vec<WorktreeInspectItem>> = pool
                .call(
                    &server_key,
                    "workstream.inspect_archive",
                    &WorkstreamGetParams { workstream_id: workstream_id.clone() },
                )
                .await;
            let mut states = res.map(|items| {
                items
                    .into_iter()
                    .map(|i| (i.session_id, i.state))
                    .collect::<HashMap<_, _>>()
            });
            let reports = targets
                .into_iter()
                .map(|(s, host)| WorktreeReport {
                    state: match &mut states {
                        Ok(m) => m
                            .remove(&s.id)
                            .unwrap_or_else(|| Err("the server didn't report on this worktree".into())),
                        Err(e) => Err(format!("{e:#}")),
                    },
                    session_id: s.id,
                    session_title: s.title,
                    repo_cwd: s.cwd,
                    host,
                })
                .collect();
            let _ = tx.send(UiEvent::ArchiveInspected { workstream_id, reports }).await;
            ctx.request_repaint();
        });
    }

    pub fn confirm_archive(&mut self) {
        let form = std::mem::take(&mut self.archive_form);
        let Some(workstream_id) = form.workstream_id else {
            return;
        };
        let Some(workstream) = self.workstream(&workstream_id).cloned() else {
            return;
        };

        if let Some(server_key) = self.workstream_server_key(&workstream_id) {
            // Without a successful check, nothing was shown to agree to removing.
            let checked = form.reports.iter().any(|r| r.state.is_ok());
            let remove = form.remove_worktrees && checked;
            self.remote_action(
                server_key,
                "workstream.archive",
                WorkstreamArchiveParams {
                    workstream_id: workstream_id.clone(),
                    keep_worktrees: !remove,
                    force_worktrees: remove && form.force,
                },
                "Could not archive workstream",
                move |app, value| {
                    if app.open_workstream_id.as_deref() == Some(workstream_id.as_str()) {
                        app.open_workstream_id = None;
                    }
                    let mut msg = format!("Archived \"{}\".", workstream.title);
                    if remove && let Ok(res) = serde_json::from_value::<WorkstreamArchiveResult>(value) {
                        msg = format!(
                            "Archived \"{}\", removed {} worktree(s).",
                            workstream.title,
                            res.removed_worktrees.len()
                        );
                        if !res.kept_worktrees.is_empty() {
                            msg.push_str(&format!(" Kept: {}", res.kept_worktrees.join("; ")));
                        }
                    }
                    app.status_banner = Some(msg);
                },
            );
            return;
        }

        for s in self.workstream_sessions(&workstream_id) {
            if s.status.is_running() {
                self.stop_session(&s.id);
            }
        }

        let to_remove: Vec<WorktreeReport> = if form.remove_worktrees {
            form.reports
                .into_iter()
                .filter(|r| r.state.is_ok() && (form.force || r.is_safe()))
                .collect()
        } else {
            Vec::new()
        };

        let now = Utc::now().timestamp();
        let _ = self.store.set_workstream_status(&workstream_id, WorkstreamStatus::Archived, now);
        if self.open_workstream_id.as_deref() == Some(workstream_id.as_str()) {
            self.open_workstream_id = None;
        }
        self.reload();

        let title = workstream.title.clone();
        if to_remove.is_empty() {
            self.status_banner = Some(format!("Archived \"{title}\"."));
            return;
        }
        let store = self.store.clone();
        let tx = self.ui_tx.clone();
        let force = form.force;
        self.runtime.spawn(async move {
            let msg = tokio::task::spawn_blocking(move || {
                let mut removed = 0;
                let mut problems = Vec::new();
                for r in to_remove {
                    let Ok(state) = &r.state else { continue };
                    match remove_session_worktree(&r.host, &r.repo_cwd, state, force) {
                        Ok(outcome) => {
                            removed += 1;
                            if let Some(b) = outcome.branch_kept {
                                problems.push(format!("kept unmerged branch {b}"));
                            }
                            if let Ok(Some(mut s)) = store.get_session(&r.session_id) {
                                s.worktree_path = None;
                                let _ = store.upsert_session(&s);
                            }
                        }
                        Err(e) => problems.push(format!("{}: {e:#}", r.session_title)),
                    }
                }
                let mut msg = format!("Archived \"{title}\", removed {removed} worktree(s).");
                if !problems.is_empty() {
                    msg.push_str(&format!(" Issues: {}", problems.join("; ")));
                }
                msg
            })
            .await
            .unwrap_or_else(|e| format!("Worktree cleanup panicked: {e}"));
            let _ = tx.send(UiEvent::Banner(msg)).await;
        });
    }

    // ---- hosts ----

    pub fn check_rex_hosts(&mut self) {
        let hosts = self.hosts.clone();
        let map = self.rex_status.clone();
        self.runtime.spawn(async move {
            for h in hosts {
                let ok = server_socket(&h).await.is_ok();
                map.lock().expect("rex map").insert(h.id, ok);
            }
        });
    }

    pub fn install_rex_on_host(&mut self, host: Host) {
        let map = self.rex_status.clone();
        self.status_banner = Some(format!("Installing rex server on {}...", host.name));
        let tx = self.ui_tx.clone();
        self.runtime.spawn(async move {
            let Some(uri) = host.ssh_uri.clone() else { return };
            let out = tokio::process::Command::new("rex")
                .args(["server", "install", "--yes", &uri])
                .output()
                .await;
            let msg = match out {
                Ok(o) if o.status.success() => {
                    map.lock().expect("rex map").insert(host.id, true);
                    format!("Installed rex server on {}.", host.name)
                }
                Ok(o) => format!(
                    "rex server install failed on {}: {}",
                    host.name,
                    String::from_utf8_lossy(&o.stderr).trim()
                ),
                Err(e) => format!("Couldn't run rex: {e}"),
            };
            let _ = tx.send(UiEvent::Banner(msg)).await;
        });
    }
}

impl eframe::App for LoomApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render(ui);
    }
}

impl LoomApp {
    /// Renders one frame of the whole window.
    pub fn render(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.terminal_focused = false;
        self.poll_omarchy_theme();
        if self.theme_dirty {
            configure_theme(&ctx, &self.theme.palette);
            loom_term::set_query_theme(self.theme.terminal.clone());
            self.theme_dirty = false;
        }
        self.poll_events();
        self.mark_open_session_seen(ctx.input(|i| i.focused));

        // Before anything reads input, so the leader never reaches a terminal.
        self.handle_leader(&ctx);

        let p = self.palette();
        if render_fullscreen_session(self, ui, &p) {
            modals::render_modals(self, &ctx, &p);
            if self.leader.armed {
                render_leader_hint(&ctx, &p, &self.key_settings.leader);
            }
            self.handle_universal_clipboard(&ctx);
            self.update_attention(&ctx);
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }

        egui::Panel::left("loom_sidebar")
            .exact_size(248.0)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
                sidebar::render_sidebar(self, ui, &p);
            });

        if let Some(banner) = self.status_banner.clone() {
            egui::Panel::bottom("loom_status_bar")
                .exact_size(32.0)
                .frame(
                    egui::Frame::NONE
                        .fill(p.surface)
                        .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                        .inner_margin(egui::Margin::symmetric(16, 6)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot_rect.center(), 3.5, p.accent);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(banner)
                                    .size(12.0)
                                    .color(p.text_secondary),
                            )
                            .truncate(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                self.status_banner = None;
                            }
                        });
                    });
                });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(p.bg))
            .show(ui, |ui| render_tab(self, ui, &p));

        modals::render_modals(self, &ctx, &p);
        if self.leader.armed {
            render_leader_hint(&ctx, &p, &self.key_settings.leader);
        }
        self.handle_universal_clipboard(&ctx);
        self.update_attention(&ctx);

        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    /// Supports Omarchy / X11 universal copy (`Ctrl+Insert`) and paste
    /// (`Shift+Insert`) in non-terminal egui widgets (such as modal text inputs)
    /// on platforms where `egui-winit` does not translate them.
    fn handle_universal_clipboard(&self, ctx: &egui::Context) {
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        if !self.terminal_focused {
            let (mut copy, mut paste) = (false, false);
            ctx.input(|i| {
                for event in &i.events {
                    if let egui::Event::Key {
                        key: egui::Key::Insert,
                        pressed: true,
                        modifiers,
                        ..
                    } = event
                    {
                        if modifiers.command_only() {
                            copy = true;
                        } else if modifiers.shift_only() {
                            paste = true;
                        }
                    }
                }
            });
            if copy {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy);
                ctx.request_repaint();
            }
            if paste {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                ctx.request_repaint();
            }
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let _ = ctx;
    }

    /// Takes the leader and the key after it out of this frame's input and
    /// does what they ask. Every other key is left for whatever has focus.
    fn handle_leader(&mut self, ctx: &egui::Context) {
        let leader = self.key_settings.leader;
        let outcomes = ctx.input_mut(|i| self.leader.filter(&leader, &mut i.events));
        for outcome in outcomes {
            match outcome {
                LeaderOutcome::Recorded(chord) => self.set_leader(chord),
                LeaderOutcome::Action(LeaderAction::Close) => self.close_top(),
                // Other actions wait until the dialog on top is closed.
                LeaderOutcome::Action(_) if self.has_sub_modal() => {}
                LeaderOutcome::Action(LeaderAction::ToggleFullscreen) => {
                    self.toggle_session_fullscreen()
                }
                LeaderOutcome::Action(LeaderAction::NewWorkstream) => self.open_new_workstream(None),
                LeaderOutcome::Action(LeaderAction::SessionHistory) => self.open_session_history(),
            }
        }
    }

    /// Closes whatever is on top: a dialog, else the open workstream, else
    /// the ticket detail. Mirrors the stacking in `modals::render_modals`.
    pub fn close_top(&mut self) {
        if self.dir_browser.open {
            self.dir_browser.open = false;
        } else if self.session_history.open {
            self.session_history.open = false;
        } else if self.pending_archive_session_id.is_some() {
            self.pending_archive_session_id = None;
        } else if self.pending_delete_session_id.is_some() {
            self.pending_delete_session_id = None;
        } else if self.add_host.open {
            self.add_host.open = false;
            self.add_host.error = None;
        } else if self.archive_form.workstream_id.is_some() {
            self.archive_form = ArchiveForm::default();
        } else if self.attach_form.open {
            self.attach_form.open = false;
        } else if self.link_form.open {
            self.link_form.open = false;
        } else if self.add_session.open {
            self.add_session.open = false;
        } else if self.rename_session.open {
            self.rename_session.open = false;
        } else if self.pending_delete_workstream_id.is_some() {
            self.pending_delete_workstream_id = None;
        } else if self.edit_workstream.open {
            self.edit_workstream.open = false;
        } else if self.new_workstream.open {
            self.new_workstream.open = false;
        } else if self.has_active_question_modal() {
            for q in self.active_session_modal_questions() {
                self.collapsed_questions.insert(q.id);
            }
        } else if self.open_workstream_id.is_some() {
            self.close_workstream();
        } else {
            self.selected_ticket_id = None;
        }
    }
}

pub fn render_tab(app: &mut LoomApp, ui: &mut egui::Ui, p: &crate::theme::Palette) {
    match app.tab {
        Tab::Board => board::render_board(app, ui, p),
        Tab::Inbox => next::render_next(app, ui, p),
        Tab::Graph => graph::render_graph(app, ui, p),
        Tab::Tracker => tracker::render_tracker(app, ui, p),
        Tab::Settings => settings::render_settings(app, ui, p),
    }
}

/// Renders the fullscreen session, if one is active, in place of the regular
/// layout. Returns whether it did.
pub fn render_fullscreen_session(
    app: &mut LoomApp,
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
) -> bool {
    let Some(sess) = app.fullscreen_session().cloned() else {
        // The session went away (deleted, workstream closed): fall back to normal.
        app.session_fullscreen = false;
        return false;
    };
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(p.bg))
        .show(ui, |ui| {
            ui.add_enabled_ui(!app.has_sub_modal(), |ui| {
                crate::views::chats::render_chat_pane(app, ui, p, &sess);
            });
        });
    true
}

/// Adds sessions that went from working (or needing you) to idle between two
/// reloads, and drops any that are no longer idle or no longer exist.
pub(crate) fn update_unseen_idle(unseen: &mut HashSet<String>, before: &[Session], after: &[Session]) {
    let prior: HashMap<&str, SessionStatus> = before.iter().map(|s| (s.id.as_str(), s.status)).collect();
    unseen.retain(|sid| {
        after
            .iter()
            .any(|s| &s.id == sid && s.status == SessionStatus::Idle)
    });
    for s in after {
        let was_busy = matches!(
            prior.get(s.id.as_str()),
            Some(SessionStatus::Working | SessionStatus::NeedsYou)
        );
        if was_busy && s.status == SessionStatus::Idle {
            unseen.insert(s.id.clone());
        }
    }
}

async fn fetch_remote_snapshot(pool: &MultiServerPool) -> RemoteSnapshot {
    let statuses = pool.server_statuses().await;
    let mut snap = RemoteSnapshot {
        statuses: statuses.clone(),
        ..Default::default()
    };

    for st in &statuses {
        if st.is_local {
            continue;
        }
        let rex_enabled = matches!(
            &st.state,
            loom_client::ConnectionState::Connected(info) if info.rex_available
        );
        snap.hosts.push(Host {
            id: server_host_id(&st.key),
            name: st.display_name.clone(),
            kind: HostKind::Ssh,
            ssh_uri: None,
            rex_enabled,
            default_repo_root: None,
        });
    }

    for ws in pool.list_workstreams(true).await {
        let host_id = server_host_id(&ws.server_key);
        snap.workstream_server
            .insert(ws.item.id.clone(), ws.server_key.clone());
        snap.workstreams.push(Workstream {
            id: ws.item.id,
            title: ws.item.title,
            ticket_id: ws.item.ticket_id,
            default_host_id: host_id,
            default_cwd: ws.item.default_cwd,
            status: ws.item.status,
            muted: ws.item.muted,
            details: ws.item.details,
            profile_id: ws.item.profile_id,
            created_at: ws.item.created_at,
            updated_at: ws.item.updated_at,
        });
    }

    for s in pool.list_sessions(true).await {
        let host_id = server_host_id(&s.server_key);
        snap.session_server
            .insert(s.item.id.clone(), s.server_key.clone());
        if let Some(prog) = s.item.program {
            snap.session_program.insert(s.item.id.clone(), prog);
        }
        snap.sessions.push(Session {
            id: s.item.id,
            workstream_id: s.item.workstream_id,
            host_id,
            title: s.item.title,
            status: s.item.status,
            rex_session_id: None,
            rex_block_id: None,
            cwd: s.item.cwd,
            worktree_path: s.item.worktree_path,
            archived_at: s.item.archived_at,
            muted: s.item.muted,
            agent_session: None,
            created_at: s.item.created_at,
            updated_at: s.item.updated_at,
        });
    }

    for l in pool.list_workstream_links().await {
        snap.links.push(l.item);
    }

    for q in pool.list_questions(Some(QuestionStatus::Pending)).await {
        snap.question_server
            .insert(q.item.id.clone(), q.server_key.clone());
        snap.questions.push(q.item);
    }

    for t in pool.list_tickets().await {
        snap.ticket_server
            .insert(t.item.id.clone(), t.server_key.clone());
        snap.tickets.push(t.item);
    }

    snap
}

fn dirs_db_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".local/share/loom/loom.db"))
        .unwrap_or_else(|| PathBuf::from("/tmp/loom.db"))
}

fn dirs_config_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config/loom"))
        .unwrap_or_else(|| PathBuf::from("/tmp/loom-config"))
}

fn dirs_theme_cfg_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config/loom/theme.json"))
        .unwrap_or_else(|| PathBuf::from("/tmp/loom-theme.json"))
}

fn dirs_key_cfg_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config/loom/keys.json"))
        .unwrap_or_else(|| PathBuf::from("/tmp/loom-keys.json"))
}

fn dirs_notify_cfg_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config/loom/notifications.json"))
        .unwrap_or_else(|| PathBuf::from("/tmp/loom-notifications.json"))
}

fn dirs_ui_cfg_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config/loom/ui.json"))
        .unwrap_or_else(|| PathBuf::from("/tmp/loom-ui.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::dirs::join_dir;

    fn app_with_data() -> LoomApp {
        let store = SqliteStore::open_in_memory().unwrap();
        store
            .upsert_ticket(&Ticket {
                id: "linear:1".into(),
                provider: "linear".into(),
                external_id: Some("1".into()),
                external_key: "ENG-1".into(),
                title: "Linear work".into(),
                description: "Details".into(),
                status: "Todo".into(),
                project: Some("ENG".into()),
                priority: None,
                assignee: None,
                labels: Vec::new(),
                url: None,
                updated_at: 1,
                profile_id: DEFAULT_PROFILE_ID.into(),
            })
            .unwrap();
        LoomApp::with_store(store, egui::Context::default())
    }

    /// Runs one headless egui frame and clears the returned texture deltas so
    /// `epaint`'s drop guard doesn't panic in tests.
    fn run_headless(
        ctx: &egui::Context,
        input: egui::RawInput,
        f: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let mut out = ctx.run_ui(input, f);
        out.textures_delta.clear();
        out
    }

    fn render_all(app: &mut LoomApp) {
        let ctx = egui::Context::default();
        let p = app.palette();
        configure_theme(&ctx, &p);
        for tab in [Tab::Board, Tab::Inbox, Tab::Graph, Tab::Tracker, Tab::Settings] {
            app.tab = tab;
            let _ = run_headless(&ctx, egui::RawInput::default(), |ui| {
                let p = app.palette();
                egui::Panel::left("s")
                    .exact_size(248.0)
                    .show(ui, |ui| sidebar::render_sidebar(app, ui, &p));
                egui::CentralPanel::default().show(ui, |ui| render_tab(app, ui, &p));
                modals::render_modals(app, ui.ctx(), &p);
            });
        }
    }

    #[test]
    fn manual_ssh_host_add_and_remove() {
        let mut app = app_with_data();
        assert_eq!(app.hosts.len(), 1);
        assert_eq!(app.hosts[0].id, "local");

        app.open_add_host();
        assert!(app.add_host.open);
        assert!(app.has_sub_modal());

        app.add_host.name = "devbox".into();
        app.add_ssh_host();
        assert!(app.add_host.error.is_some());
        assert!(app.add_host.open);
        assert_eq!(app.add_host.name, "devbox");

        app.add_host.uri = "tim@10.0.0.42".into();
        app.add_ssh_host();
        assert!(app.add_host.error.is_none());
        assert!(!app.add_host.open);
        assert!(app.add_host.name.is_empty());
        assert_eq!(app.hosts.len(), 2);

        app.remove_ssh_host("ssh:devbox");
        assert_eq!(app.hosts.len(), 1);
    }

    #[test]
    fn picked_directory_fills_matching_open_form_only() {
        let mut app = app_with_data();
        app.add_host.name = "devbox".into();
        app.add_host.uri = "tim@10.0.0.42".into();
        app.add_ssh_host();
        assert!(app.is_local_host("local"));
        assert!(!app.is_local_host("ssh:devbox"));

        // Closed form: result is dropped.
        app.apply_picked_directory(DirPickTarget::NewWorkstream, "local", "/srv/a".into());
        assert_ne!(app.new_workstream.cwd, "/srv/a");

        // Open form on the same host: applied, delivered through the event loop.
        app.open_new_workstream(None);
        app.new_workstream.host_id = "local".into();
        app.ui_tx
            .try_send(UiEvent::DirectoryPicked {
                target: DirPickTarget::NewWorkstream,
                host_id: "local".into(),
                path: "/srv/a".into(),
            })
            .unwrap();
        app.poll_events();
        assert_eq!(app.new_workstream.cwd, "/srv/a");

        // Host changed while picking: ignored.
        app.new_workstream.host_id = "ssh:devbox".into();
        app.apply_picked_directory(DirPickTarget::NewWorkstream, "local", "/srv/b".into());
        assert_eq!(app.new_workstream.cwd, "/srv/a");
        // A remote pick for the remote host applies.
        app.apply_picked_directory(DirPickTarget::NewWorkstream, "ssh:devbox", "/srv/r".into());
        assert_eq!(app.new_workstream.cwd, "/srv/r");

        // Add-session form targets its own cwd.
        app.add_session.open = true;
        app.add_session.host_id = "local".into();
        app.apply_picked_directory(DirPickTarget::AddSession, "local", "/srv/c".into());
        assert_eq!(app.add_session.cwd, "/srv/c");
        assert_eq!(app.new_workstream.cwd, "/srv/r");

        render_all(&mut app);
    }

    fn wait_for_listing(app: &mut LoomApp) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.dir_browser.pending.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            app.poll_events();
        }
        assert!(app.dir_browser.pending.is_empty(), "listing timed out");
    }

    #[test]
    fn dir_browser_completes_and_selects() {
        let root = std::env::temp_dir().join(format!("loom-browse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("repo/src")).unwrap();
        std::fs::create_dir_all(root.join("repo/.git")).unwrap();
        std::fs::create_dir_all(root.join("notes")).unwrap();
        let root_s = root.to_string_lossy().into_owned();

        let mut app = app_with_data();
        app.open_new_workstream(None);
        app.new_workstream.host_id = "local".into();
        // Driven against the local host so the real listing script runs.
        app.open_dir_browser(DirPickTarget::NewWorkstream, "local".into(), &root_s);
        assert!(app.dir_browser.open);
        assert_eq!(app.dir_browser.query, format!("{root_s}/"));
        render_all(&mut app);
        wait_for_listing(&mut app);
        let b = &app.dir_browser;
        let names: Vec<&str> = b.matches().iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["notes", "repo"]);
        let resolved = match b.current() {
            Some(Ok(l)) => l.path.clone(),
            other => panic!("no listing: {other:?}"),
        };
        // No partial: choosing picks the typed directory itself.
        assert_eq!(b.selection(), Some(resolved.clone()));
        // The highlighted child was prefetched.
        assert!(b.listings.contains_key(&join_dir(&resolved, "notes")));

        // Typing a partial filters the same listing without a new fetch.
        app.dir_browser.set_query(format!("{root_s}/re"));
        app.dir_browser_sync();
        assert!(app.dir_browser.current().is_some());
        let b = &app.dir_browser;
        assert_eq!(b.matches().len(), 1);
        assert!(b.highlighted().unwrap().is_repo);
        assert_eq!(b.selection(), Some(join_dir(&resolved, "repo")));

        // Tab-completing descends into the match.
        app.dir_browser.descend("repo");
        app.dir_browser_sync();
        wait_for_listing(&mut app);
        assert_eq!(app.dir_browser.query, format!("{root_s}/repo/"));
        let names: Vec<String> = app.dir_browser.matches().iter().map(|d| d.name.clone()).collect();
        assert_eq!(names, vec!["src"]);
        app.dir_browser.show_hidden = true;
        assert_eq!(app.dir_browser.matches().len(), 2);

        // A bad path shows an error and can't be chosen.
        app.dir_browser.set_query(format!("{root_s}/missing/"));
        app.dir_browser_sync();
        wait_for_listing(&mut app);
        assert!(matches!(app.dir_browser.current(), Some(Err(_))));
        assert_eq!(app.dir_browser.selection(), None);
        render_all(&mut app);

        // Responses from an earlier open are ignored.
        let stale = app.dir_browser.generation - 1;
        app.apply_dir_listing(stale, "/x".into(), Ok(DirListing { path: "/x".into(), dirs: vec![] }));
        assert!(!app.dir_browser.listings.contains_key("/x"));

        app.dir_browser_select(join_dir(&resolved, "repo"));
        assert!(!app.dir_browser.open);
        assert_eq!(app.new_workstream.cwd, join_dir(&resolved, "repo"));

        // Closing the target form closes the browser.
        app.open_dir_browser(DirPickTarget::NewWorkstream, "local".into(), &root_s);
        app.new_workstream.open = false;
        render_all(&mut app);
        assert!(!app.dir_browser.open);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn workstream_workflow_end_to_end() {
        let mut app = app_with_data();
        render_all(&mut app);

        // New ticketed workstream; the add-session form opens prefilled.
        app.open_new_workstream(Some("linear:1".into()));
        assert_eq!(app.new_workstream.title, "Linear work");
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let uid = app.open_workstream_id.clone().expect("workstream opened");
        assert!(app.add_session.open);
        assert_eq!(app.add_session.cwd, "/tmp");

        app.skip_launch = true;
        app.add_session.use_worktree = false;
        app.create_session_from_form();
        assert_eq!(app.workstream_sessions(&uid).len(), 1);
        assert_eq!(app.workstream_sessions(&uid)[0].title, "Session 1");
        assert!(app.selected_session_id.is_some());

        // Starting a workstream for the same ticket reopens it instead.
        app.open_workstream_id = None;
        app.open_new_workstream(Some("linear:1".into()));
        assert!(!app.new_workstream.open);
        assert_eq!(app.open_workstream_id.as_deref(), Some(uid.as_str()));

        // One-off workstream blocked by the ticketed one.
        app.open_new_workstream(None);
        app.new_workstream.title = "Scratch".into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let one_off = app.open_workstream_id.clone().unwrap();
        app.open_link_form(&one_off, Some(uid.clone()));
        app.link_form.kind = LinkChoice::BlockedBy;
        app.save_link_form();
        assert_eq!(app.blocked_by(&one_off).len(), 1);

        render_all(&mut app);
        app.open_workstream_id = Some(uid.clone());
        render_all(&mut app);

        // Detach and re-attach the ticket to the one-off.
        app.detach_ticket(&uid);
        app.attach_ticket(&one_off, "linear:1");
        assert_eq!(app.workstream(&one_off).unwrap().ticket_id.as_deref(), Some("linear:1"));

        // Archive without worktrees.
        app.open_archive(&uid);
        assert!(!app.archive_form.inspecting);
        app.confirm_archive();
        assert_eq!(app.workstream(&uid).unwrap().status, WorkstreamStatus::Archived);
        assert!(app.blocked_by(&one_off).is_empty(), "archived blockers don't count");
        render_all(&mut app);
    }

    /// Runs the event loop until `done`, or fails after 10 seconds.
    fn poll_until(app: &mut LoomApp, what: &str, done: impl Fn(&LoomApp) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(app) {
            assert!(Instant::now() < deadline, "timed out: {what}; banner: {:?}", app.status_banner);
            std::thread::sleep(Duration::from_millis(10));
            app.poll_events();
        }
    }

    /// An app paired with a real `loomd` as `server:box`.
    fn app_with_server(dir: &Path) -> (LoomApp, loom_server::LoomServer) {
        let mut app = app_with_data();
        app.skip_launch = true;
        let cfg = loom_server::ServerConfig {
            db_path: dir.join("loom.db"),
            config_dir: dir.join("config"),
            socket_path: dir.join("control.sock"),
            enable_notifications: false,
            reattach_sessions: false,
            background_tracker_sync: false,
        };
        let store = SqliteStore::open_in_memory().unwrap();
        let pool = app.pool.clone();
        let (server, snap) = app.runtime.block_on(async {
            let server = loom_server::LoomServer::start_with_store(store, cfg).await.unwrap();
            let remote = server.remote();
            remote
                .update_settings(RemoteSettings {
                    enabled: true,
                    bind_address: Some("127.0.0.1".into()),
                    port: 0,
                })
                .unwrap();
            let status = remote.status();
            let (address, fingerprint) = (status.address.unwrap(), status.fingerprint.unwrap());
            let code = remote.begin_pairing().unwrap().code;
            let welcome = pair_remote(&address, &code, "test", &fingerprint).await.unwrap();
            let endpoint = ServerEndpoint::Wss { address, fingerprint, token: welcome.token.unwrap() };
            pool.add_server("box", "Box", endpoint).await;
            pool.wait_connected("box", Duration::from_secs(5)).await.unwrap();
            (server, fetch_remote_snapshot(&pool).await)
        });
        app.apply_remote_snapshot(snap);
        app.reload();
        (app, server)
    }

    #[test]
    fn creating_on_a_paired_server_goes_to_that_server() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, server) = app_with_server(dir.path());
        let cwd = dir.path().to_string_lossy().into_owned();

        app.open_new_workstream(None);
        app.set_new_workstream_host("server:box".into());
        assert_eq!(app.new_workstream.cwd, "", "a local path isn't offered for the server");
        app.new_workstream.title = "Remote work".into();

        // Browsing lists the server's directories.
        app.open_dir_browser(DirPickTarget::NewWorkstream, "server:box".into(), &cwd);
        poll_until(&mut app, "dir.list", |a| a.dir_browser.current().is_some());
        assert!(app.dir_browser.current().unwrap().is_ok());
        app.dir_browser_select(cwd.clone());
        assert_eq!(app.new_workstream.cwd, cwd);

        app.create_workstream_from_form();
        app.create_workstream_from_form(); // a second click must not create another
        poll_until(&mut app, "workstream.create", |a| !a.new_workstream.creating);
        assert_eq!(app.status_banner, None);
        assert!(!app.new_workstream.open);
        let on_server = server.store().list_workstreams(true).unwrap();
        assert_eq!(on_server.len(), 1);
        assert_eq!(on_server[0].title, "Remote work");
        assert_eq!(on_server[0].default_host_id, "local");
        assert!(app.store.list_workstreams(true).unwrap().is_empty());
        let wid = on_server[0].id.clone();
        assert_eq!(app.open_workstream_id.as_deref(), Some(wid.as_str()));

        // The add-session form follows, limited to that server.
        assert!(app.add_session.open);
        let ws = app.workstream(&wid).unwrap().clone();
        let hosts: Vec<_> = app.session_hosts(&ws).into_iter().map(|h| h.id).collect();
        assert_eq!(hosts, ["server:box"]);
        app.create_session_from_form();
        poll_until(&mut app, "session.create", |a| !a.add_session.creating);
        assert_eq!(app.status_banner, None);
        assert!(!app.add_session.open);
        let sessions = server.store().list_sessions(Some(&wid)).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(app.selected_session_id.as_deref(), Some(sessions[0].id.as_str()));
        assert!(app.store.list_sessions(None).unwrap().is_empty());
    }

    #[test]
    fn remote_workstream_survives_a_ticket_the_server_lacks_and_reports_errors() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, server) = app_with_server(dir.path());

        app.open_new_workstream(Some("linear:1".into()));
        app.set_new_workstream_host("server:box".into());
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        poll_until(&mut app, "workstream.create", |a| !a.new_workstream.creating);
        let on_server = server.store().list_workstreams(true).unwrap();
        assert_eq!(on_server.len(), 1);
        assert_eq!(on_server[0].ticket_id, None);
        assert_eq!(app.open_workstream_id.as_deref(), Some(on_server[0].id.as_str()));
        assert!(app.status_banner.take().unwrap().contains("could not attach its ticket"));

        // An unreachable server leaves the form open to retry.
        app.open_new_workstream(None);
        app.new_workstream.host_id = "server:gone".into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        poll_until(&mut app, "failed create", |a| !a.new_workstream.creating);
        assert!(app.new_workstream.open);
        assert!(app.status_banner.as_deref().unwrap().contains("Could not create workstream"));
    }

    /// A workstream on the server with one unlaunched session, opened.
    fn remote_workstream(app: &mut LoomApp, title: &str) -> (String, String) {
        app.open_new_workstream(None);
        app.set_new_workstream_host("server:box".into());
        app.new_workstream.title = title.into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        poll_until(app, "create workstream", |a| !a.new_workstream.creating);
        app.create_session_from_form();
        poll_until(app, "create session", |a| !a.add_session.creating);
        (app.open_workstream_id.clone().unwrap(), app.selected_session_id.clone().unwrap())
    }

    #[test]
    fn workstream_actions_go_to_the_server_that_owns_them() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, server) = app_with_server(dir.path());
        let store = server.store();
        store.upsert_ticket(&app.tickets[0].clone()).unwrap();
        let (a, _) = remote_workstream(&mut app, "A");
        let (b, _) = remote_workstream(&mut app, "B");
        let on_server = |id: &str| store.get_workstream(id).unwrap();

        app.open_edit_workstream(&a);
        app.edit_workstream.title = "A2".into();
        app.edit_workstream.details = "Notes".into();
        app.save_edit_workstream();
        poll_until(&mut app, "edit", |x| !x.edit_workstream.open);
        let w = on_server(&a).unwrap();
        assert_eq!((w.title.as_str(), w.details.as_str(), w.default_host_id.as_str()), ("A2", "Notes", "local"));

        app.toggle_workstream_muted(&a);
        poll_until(&mut app, "mute", |x| x.workstream(&a).unwrap().muted);
        assert!(on_server(&a).unwrap().muted);

        app.attach_form.open = true;
        app.attach_form.workstream_id = a.clone();
        app.attach_ticket(&a, "linear:1");
        poll_until(&mut app, "attach", |x| !x.attach_form.open);
        assert_eq!(on_server(&a).unwrap().ticket_id.as_deref(), Some("linear:1"));
        app.detach_ticket(&a);
        poll_until(&mut app, "detach", |x| x.workstream(&a).unwrap().ticket_id.is_none());

        app.open_link_form(&a, Some(b.clone()));
        app.link_form.kind = LinkChoice::BlockedBy;
        app.save_link_form();
        poll_until(&mut app, "link", |x| !x.link_form.open);
        assert_eq!(app.blocked_by(&a).len(), 1);
        assert_eq!(store.list_workstream_links().unwrap().len(), 1);
        app.remove_link(&b, &a);
        poll_until(&mut app, "unlink", |x| x.workstream_links.is_empty());

        // Links can't span machines.
        app.open_new_workstream(None);
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let local = app.open_workstream_id.clone().unwrap();
        app.add_session.open = false;
        app.open_link_form(&local, Some(a.clone()));
        assert!(!app.link_form.open);
        assert!(app.status_banner.take().unwrap().contains("different machines"));

        app.open_workstream(&a, None);
        app.open_archive(&a);
        app.confirm_archive();
        poll_until(&mut app, "archive", |x| x.status_banner.is_some());
        assert_eq!(app.status_banner.take().as_deref(), Some("Archived \"A2\"."));
        assert_eq!(app.open_workstream_id, None);
        assert_eq!(on_server(&a).unwrap().status, WorkstreamStatus::Archived);
        app.unarchive_workstream(&a);
        poll_until(&mut app, "unarchive", |x| {
            x.workstream(&a).unwrap().status == WorkstreamStatus::Active
        });

        app.open_workstream(&a, None);
        app.delete_workstream(&a);
        poll_until(&mut app, "delete", |x| x.status_banner.is_some());
        assert_eq!(app.status_banner.take().as_deref(), Some("Deleted \"A2\"."));
        assert!(app.workstream(&a).is_none());
        assert_eq!(app.open_workstream_id, None);
        assert!(on_server(&a).is_none());

        // Failures are reported, not shown as success.
        store.delete_workstream(&b).unwrap();
        app.delete_workstream(&b);
        poll_until(&mut app, "failed delete", |x| x.status_banner.is_some());
        assert!(app.status_banner.as_deref().unwrap().starts_with("Could not delete workstream"));
    }

    #[test]
    fn archiving_a_remote_workstream_cleans_up_worktrees_on_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        for args in [
            &["init", "-q"][..],
            &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"][..],
        ] {
            let st = std::process::Command::new("git").arg("-C").arg(&repo).args(args).status().unwrap();
            assert!(st.success());
        }
        let (mut app, server) = app_with_server(dir.path());
        let (wid, _) = remote_workstream(&mut app, "A");
        let mut paths = Vec::new();
        for _ in 0..2 {
            app.open_add_session(&wid);
            app.add_session.cwd = repo.to_string_lossy().into_owned();
            app.add_session.use_worktree = true;
            app.create_session_from_form();
            poll_until(&mut app, "create session", |a| !a.add_session.creating);
            assert_eq!(app.status_banner, None);
            let wt = app.open_session().unwrap().worktree_path.clone().unwrap();
            paths.push(PathBuf::from(wt));
        }
        std::fs::write(paths[1].join("wip.txt"), "unsaved").unwrap();

        app.open_archive(&wid);
        assert!(app.archive_form.inspecting);
        poll_until(&mut app, "inspect", |a| !a.archive_form.inspecting);
        assert_eq!(app.archive_form.reports.len(), 2);
        assert_eq!(app.archive_form.reports.iter().filter(|r| r.is_safe()).count(), 1);
        app.confirm_archive();
        poll_until(&mut app, "archive", |a| a.status_banner.is_some());
        let msg = app.status_banner.clone().unwrap();
        assert!(msg.contains("removed 1 worktree(s)") && msg.contains("uncommitted"), "{msg}");
        assert!(!paths[0].exists());
        assert!(paths[1].join("wip.txt").exists());
        assert_eq!(server.store().get_workstream(&wid).unwrap().unwrap().status, WorkstreamStatus::Archived);
    }

    #[test]
    fn session_actions_go_to_the_server_that_owns_them() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, server) = app_with_server(dir.path());
        let (wid, first) = remote_workstream(&mut app, "A");
        app.open_add_session(&wid);
        app.create_session_from_form();
        poll_until(&mut app, "create session", |a| !a.add_session.creating);
        let second = app.selected_session_id.clone().unwrap();
        assert_ne!(first, second);
        let on_server = |id: &str| server.store().get_session(id).unwrap();

        app.open_rename_session(&second);
        app.rename_session.title = "Renamed".into();
        app.save_rename_session();
        poll_until(&mut app, "rename", |a| !a.rename_session.open);
        assert_eq!(on_server(&second).unwrap().title, "Renamed");

        app.archive_session(&second);
        poll_until(&mut app, "archive", |a| a.selected_session_id.as_deref() == Some(first.as_str()));
        assert!(on_server(&second).unwrap().is_archived());
        assert!(app.session(&second).unwrap().is_archived());

        app.restore_session(&second);
        poll_until(&mut app, "restore", |a| a.selected_session_id.as_deref() == Some(second.as_str()));
        assert!(!on_server(&second).unwrap().is_archived());

        app.delete_session(&second);
        poll_until(&mut app, "delete", |a| a.selected_session_id.as_deref() == Some(first.as_str()));
        assert!(on_server(&second).is_none());
        assert!(app.session(&second).is_none());
        assert_eq!(app.status_banner, None);
    }

    #[test]
    fn history_lists_and_reopens_sessions_on_their_server() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, server) = app_with_server(dir.path());
        app.open_session_history();
        poll_until(&mut app, "history.list", |a| a.session_history.loading_hosts.is_empty());
        assert_eq!(app.session_history.failed_hosts.get("server:box"), None);
        assert!(app.session_history.entries_by_host.contains_key("server:box"));

        let entry = |id: &str, dir: &str| HistorySession {
            agent: HistoryAgent::Claude,
            id: id.into(),
            title: format!("Past work {id}"),
            dir: dir.into(),
            time_ms: 1,
        };
        app.reopen_history_session("server:box", &entry("one", "/srv/app/.loom-worktrees/x"));
        poll_until(&mut app, "reopen", |a| a.selected_session_id.is_some());
        assert_eq!(app.status_banner, None);
        assert_eq!(app.last_launched_argv.as_deref().unwrap(), ["claude", "--resume", "one"]);
        let first = app.selected_session_id.clone().unwrap();
        let ws = server.store().list_workstreams(true).unwrap();
        assert_eq!(ws.len(), 1);
        assert_eq!(ws[0].default_cwd, "/srv/app");
        assert_eq!(app.open_workstream_id.as_deref(), Some(ws[0].id.as_str()));
        let sess = server.store().get_session(&first).unwrap().unwrap();
        assert_eq!((sess.title.as_str(), sess.cwd.as_str()), ("Past work one", "/srv/app/.loom-worktrees/x"));
        assert!(app.store.list_workstreams(true).unwrap().is_empty());

        // Another one from the same project joins that workstream.
        app.reopen_history_session("server:box", &entry("two", "/srv/app"));
        poll_until(&mut app, "reopen", |a| a.selected_session_id.as_deref() != Some(first.as_str()));
        assert_eq!(server.store().list_workstreams(true).unwrap().len(), 1);
        assert_eq!(server.store().list_sessions(None).unwrap().len(), 2);

        // Picking it again jumps to it.
        app.close_workstream();
        app.reopen_history_session("server:box", &entry("one", "/srv/app/.loom-worktrees/x"));
        assert_eq!(app.selected_session_id.as_deref(), Some(first.as_str()));
    }

    #[test]
    fn posting_a_remote_summary_asks_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, server) = app_with_server(dir.path());
        server.store().upsert_ticket(&app.tickets[0].clone()).unwrap();
        let (wid, sid) = remote_workstream(&mut app, "A");
        app.attach_form.open = true;
        app.attach_form.workstream_id = wid.clone();
        app.attach_ticket(&wid, "linear:1");
        poll_until(&mut app, "attach", |a| !a.attach_form.open);
        app.post_summary_to_tracker(&sid);
        poll_until(&mut app, "post", |a| a.status_banner.is_some());
        // The test server has no tracker, so its own error is what comes back.
        assert_eq!(
            app.status_banner.as_deref(),
            Some("Failed to post comment: no linear tracker is set up")
        );
    }

    #[test]
    fn files_and_images_are_copied_to_the_server_and_pasted_by_path() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, server) = app_with_server(dir.path());
        server.store().upsert_host(&Host { rex_enabled: false, ..local_host() }).unwrap();
        let (wid, _) = remote_workstream(&mut app, "A");
        let pool = app.pool.clone();
        let cat: SessionView = app
            .runtime
            .block_on(pool.call(
                "box",
                "session.create",
                &SessionCreateParams {
                    workstream_id: wid,
                    title: Some("cat".into()),
                    host_id: None,
                    cwd: Some("/tmp".into()),
                    use_worktree: false,
                    command: vec!["/bin/cat".into()],
                    launch: true,
                },
            ))
            .unwrap();
        let snap = app.runtime.block_on(fetch_remote_snapshot(&pool));
        app.apply_remote_snapshot(snap);
        app.reload();

        // The path the terminal was given for a file with this name part.
        let pasted = |app: &mut LoomApp, needle: &str| -> PathBuf {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                app.poll_events();
                let text = server.manager().read_tail(&cat.id, 100).unwrap_or_default().replace('\n', "");
                if let Some(at) = text.find(needle)
                    && let Some(start) = text[..at].rfind("/loom-upload-")
                {
                    let root = std::env::temp_dir();
                    return PathBuf::from(format!("{}{}", root.display(), &text[start..at + needle.len()]));
                }
                assert!(Instant::now() < deadline, "not pasted; banner {:?}; {text}", app.status_banner);
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        // Larger than one message, and an exact multiple of the chunk size.
        let big: Vec<u8> = (0..2 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
        let src = dir.path().join("big.bin");
        std::fs::write(&src, &big).unwrap();
        let target = app.paste_target(&cat.id).unwrap();
        app.runtime.block_on(crate::clipboard::deliver_file_to_session(
            target.clone(),
            cat.id.clone(),
            loom_term::TerminalMode::empty(),
            src.clone(),
            app.ui_tx.clone(),
            app.egui_ctx.clone(),
        ));
        let there = pasted(&mut app, "big.bin");
        assert_ne!(there, src);
        assert!(std::fs::read(&there).unwrap() == big);
        std::fs::remove_dir_all(there.parent().unwrap()).unwrap();

        let ctx = app.egui_ctx.clone();
        app.paste_image_bytes(&cat.id, loom_term::TerminalMode::empty(), b"img".to_vec(), "png", ctx.clone());
        let there = pasted(&mut app, ".png");
        assert_eq!(std::fs::read(&there).unwrap(), b"img");
        std::fs::remove_dir_all(there.parent().unwrap()).unwrap();
        assert_eq!(app.status_banner, None);

        // Folders are refused with a reason.
        app.runtime.block_on(crate::clipboard::deliver_file_to_session(
            target,
            cat.id.clone(),
            loom_term::TerminalMode::empty(),
            dir.path().to_path_buf(),
            app.ui_tx.clone(),
            ctx,
        ));
        poll_until(&mut app, "refusal", |a| a.status_banner.is_some());
        assert!(app.status_banner.as_deref().unwrap().contains("not folders"));
        let _: serde_json::Value = app
            .runtime
            .block_on(pool.call("box", "session.stop", &SessionIdParams { session_id: cat.id.clone() }))
            .unwrap();
    }

    /// A one-off workstream with one unlaunched session, opened.
    fn app_with_session() -> (LoomApp, String, String) {
        let mut app = app_with_data();
        app.skip_launch = true;
        app.open_new_workstream(None);
        app.new_workstream.title = "Scratch".into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().unwrap();
        app.add_session.use_worktree = false;
        app.create_session_from_form();
        let sid = app.selected_session_id.clone().unwrap();
        (app, wid, sid)
    }

    #[test]
    fn editing_a_workstream_saves_title_defaults_and_mute() {
        let (mut app, wid, sid) = app_with_session();
        app.open_edit_workstream(&wid);
        assert!(app.edit_workstream.open && app.has_sub_modal());
        assert_eq!(app.edit_workstream.title, "Scratch");
        render_all(&mut app);

        // Blank fields don't save.
        app.edit_workstream.title = "  ".into();
        app.save_edit_workstream();
        assert!(app.edit_workstream.open);
        assert_eq!(app.workstream(&wid).unwrap().title, "Scratch");

        app.edit_workstream.title = "Renamed".into();
        app.edit_workstream.cwd = " /var/tmp ".into();
        app.edit_workstream.details = " Why it matters \n".into();
        app.edit_workstream.muted = true;
        app.save_edit_workstream();
        assert!(!app.edit_workstream.open);
        let w = app.workstream(&wid).unwrap();
        assert_eq!((w.title.as_str(), w.default_cwd.as_str(), w.muted), ("Renamed", "/var/tmp", true));
        assert_eq!(w.details, "Why it matters");
        assert_eq!(app.session(&sid).unwrap().cwd, "/tmp", "existing sessions keep their directory");

        // A picked directory lands in the edit form while it's open.
        app.open_edit_workstream(&wid);
        assert_eq!(app.edit_workstream.details, "Why it matters");
        app.apply_picked_directory(DirPickTarget::EditWorkstream, "local", "/srv".into());
        assert_eq!(app.edit_workstream.cwd, "/srv");

        app.toggle_workstream_muted(&wid);
        assert!(!app.workstream(&wid).unwrap().muted);
        render_all(&mut app);
    }

    #[test]
    fn deleting_a_workstream_removes_it_and_closes_it() {
        let (mut app, wid, sid) = app_with_session();
        app.pending_delete_workstream_id = Some(wid.clone());
        assert!(app.has_sub_modal());
        render_all(&mut app);

        app.delete_workstream(&wid);
        assert!(app.workstream(&wid).is_none());
        assert!(app.session(&sid).is_none());
        assert!(app.open_workstream_id.is_none());
        assert!(app.selected_session_id.is_none());
        assert!(app.status_banner.as_deref().unwrap_or("").contains("Deleted \"Scratch\""));
        render_all(&mut app);
    }

    #[test]
    fn renaming_a_session_trims_and_rejects_blank_titles() {
        let (mut app, _wid, sid) = app_with_session();
        app.open_rename_session(&sid);
        assert!(app.rename_session.open && app.has_sub_modal());
        assert_eq!(app.rename_session.title, "Session 1");
        render_all(&mut app);

        app.rename_session.title = "   ".into();
        app.save_rename_session();
        assert!(app.rename_session.open);
        assert_eq!(app.session(&sid).unwrap().title, "Session 1");

        app.store.set_session_muted(&sid, true).unwrap();
        app.reload();
        app.rename_session.title = "  Tests ".into();
        app.save_rename_session();
        assert!(!app.rename_session.open);
        let s = app.session(&sid).unwrap();
        assert_eq!(s.title, "Tests");
        assert!(s.muted, "renaming keeps the mute");
    }

    #[test]
    fn session_mute_toggles_and_clicked_notifications_open_the_session() {
        let (mut app, wid, sid) = app_with_session();
        app.toggle_session_muted(&sid);
        assert!(app.session(&sid).unwrap().muted);
        render_all(&mut app);
        app.toggle_session_muted(&sid);
        assert!(!app.session(&sid).unwrap().muted);

        app.close_workstream();
        app.selected_session_id = None;
        app.open_notified_session(&sid);
        assert_eq!(app.open_workstream_id.as_deref(), Some(wid.as_str()));
        assert_eq!(app.selected_session_id.as_deref(), Some(sid.as_str()));
        assert_eq!(app.open_session().map(|s| s.id.as_str()), Some(sid.as_str()));
    }

    #[test]
    fn notification_settings_apply_to_the_notifier_and_save() {
        let dir = std::env::temp_dir().join(format!("loom-ui-notify-{}", uuid::Uuid::new_v4()));
        let mut app = app_with_data();
        app.notify_cfg_path = Some(dir.join("notifications.json"));
        app.notification_settings.idle = false;
        app.notification_settings.question_sound = false;
        app.save_notification_settings();
        assert!(!app.manager.notifier().settings().idle);
        assert!(!app.manager.notifier().settings().question_sound);

        app.notification_settings = NotificationSettings::default();
        app.load_notification_settings();
        assert!(!app.notification_settings.idle);
        assert!(!app.notification_settings.question_sound);
        render_all(&mut app);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn remote_questions_ding_only_for_new_unmuted_questions_when_enabled() {
        use loom_client::{ConnectionState, ServerStatus};
        use loom_core::control::ServerInfo;
        use loom_core::models::{Question, QuestionOption, QuestionStatus};

        let mut app = app_with_data();
        app.skip_launch = true;
        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().unwrap();
        app.open_add_session(&wid);
        app.add_session.title = "Remote Agent".into();
        app.add_session.use_worktree = false;
        app.create_session_from_form();

        let mut ws = app.workstream(&wid).unwrap().clone();
        ws.id = "rws-1".into();
        let mut sess = app.workstream_sessions(&wid)[0].clone();
        sess.id = "rs-1".into();
        sess.workstream_id = ws.id.clone();

        let mk_question = |id: &str, session_id: &str| Question {
            id: id.into(),
            session_id: session_id.into(),
            workstream_id: ws.id.clone(),
            prompt: "Proceed?".into(),
            context: String::new(),
            options: vec![QuestionOption {
                id: "yes".into(),
                label: "Yes".into(),
                description: String::new(),
                recommended: false,
            }],
            multi_select: false,
            allow_custom: true,
            status: QuestionStatus::Pending,
            answer: None,
            created_at: 1,
            answered_at: None,
        };
        let mk_snap = |questions: Vec<Question>, sess_muted: bool, ws_muted: bool| {
            let mut w = ws.clone();
            w.muted = ws_muted;
            let mut s = sess.clone();
            s.muted = sess_muted;
            let question_server = questions
                .iter()
                .map(|q| (q.id.clone(), "srv-1".to_string()))
                .collect();
            RemoteSnapshot {
                statuses: vec![ServerStatus {
                    key: "srv-1".into(),
                    display_name: "Box".into(),
                    is_local: false,
                    state: ConnectionState::Connected(ServerInfo {
                        server_id: "srv-1".into(),
                        name: "Box".into(),
                        hostname: "box".into(),
                        loom_version: "0.4.1".into(),
                        protocol: 2,
                        rex_available: false,
                    }),
                }],
                workstreams: vec![w],
                sessions: vec![s],
                questions,
                question_server,
                ..Default::default()
            }
        };

        // Initial connect snapshot seeds existing questions without dinging.
        app.apply_remote_snapshot(mk_snap(vec![mk_question("q-existing", &sess.id)], false, false));
        assert_eq!(app.remote_question_dings, 0);

        // A brand-new unmuted remote question dings once.
        app.apply_remote_snapshot(mk_snap(
            vec![mk_question("q-existing", &sess.id), mk_question("q-new-1", &sess.id)],
            false,
            false,
        ));
        assert_eq!(app.remote_question_dings, 1);

        // Repeating the same snapshot does not ding again.
        app.apply_remote_snapshot(mk_snap(
            vec![mk_question("q-existing", &sess.id), mk_question("q-new-1", &sess.id)],
            false,
            false,
        ));
        assert_eq!(app.remote_question_dings, 1);

        // Muted session suppresses the ding.
        app.apply_remote_snapshot(mk_snap(vec![mk_question("q-muted-s", &sess.id)], true, false));
        assert_eq!(app.remote_question_dings, 1);

        // Muted workstream suppresses the ding.
        app.apply_remote_snapshot(mk_snap(vec![mk_question("q-muted-w", &sess.id)], false, true));
        assert_eq!(app.remote_question_dings, 1);

        // Turning off question_sound suppresses the ding.
        app.notification_settings.question_sound = false;
        app.apply_remote_snapshot(mk_snap(vec![mk_question("q-off", &sess.id)], false, false));
        assert_eq!(app.remote_question_dings, 1);
    }

    #[test]
    fn workstream_modal_preserves_tab_and_closes_with_the_leader() {
        let mut app = app_with_data();
        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let uid = app.open_workstream_id.clone().expect("workstream opened");
        app.add_session.open = false;
        app.close_workstream();

        // Opening a workstream from Graph keeps Graph active underneath the modal.
        app.tab = Tab::Graph;
        app.open_workstream(&uid, None);
        assert_eq!(app.tab, Tab::Graph);
        assert_eq!(app.open_workstream_id.as_deref(), Some(uid.as_str()));

        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        let frame = |app: &mut LoomApp, events: Vec<egui::Event>| {
            let _ = run_headless(&ctx, input_with(events), |ui| app.render(ui));
        };

        // Escape belongs to the session: it never closes the workstream.
        frame(&mut app, vec![press(egui::Key::Escape)]);
        assert_eq!(app.open_workstream_id.as_deref(), Some(uid.as_str()));

        // With a dialog on top, leader then q closes the dialog first.
        app.open_add_session(&uid);
        assert!(app.has_sub_modal());
        frame(&mut app, leader_then(egui::Key::Q));
        assert!(!app.add_session.open);
        assert_eq!(app.open_workstream_id.as_deref(), Some(uid.as_str()));

        // Then the workstream.
        frame(&mut app, leader_then(egui::Key::Q));
        assert!(app.open_workstream_id.is_none());
        assert_eq!(app.tab, Tab::Graph);
    }

    #[test]
    fn loom_shortcuts_only_run_after_the_leader() {
        let mut app = app_with_data();
        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        let frame = |app: &mut LoomApp, events: Vec<egui::Event>| {
            let _ = run_headless(&ctx, input_with(events), |ui| app.render(ui));
        };

        let ctrl = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        };
        frame(&mut app, vec![ctrl(egui::Key::N), ctrl(egui::Key::H)]);
        assert!(!app.new_workstream.open && !app.session_history.open);

        frame(&mut app, leader_then(egui::Key::N));
        assert!(app.new_workstream.open);
        assert!(!app.leader.armed);
    }

    #[test]
    fn recorded_leader_is_used_and_saved() {
        let dir = std::env::temp_dir().join(format!("loom-ui-keys-{}", uuid::Uuid::new_v4()));
        let mut app = app_with_data();
        app.key_cfg_path = Some(dir.join("keys.json"));
        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());

        app.leader.recording = true;
        let alt_x = || {
            vec![
                key_event(egui::Key::X, true, egui::Modifiers::ALT),
                key_event(egui::Key::X, false, egui::Modifiers::ALT),
            ]
        };
        let _ = run_headless(&ctx, input_with(alt_x()), |ui| app.render(ui));
        assert_eq!(app.key_settings.leader.to_string(), "Alt+X");
        app.load_key_settings();
        assert_eq!(app.key_settings.leader.to_string(), "Alt+X");

        let mut events = alt_x();
        events.push(press(egui::Key::H));
        let _ = run_headless(&ctx, input_with(events), |ui| app.render(ui));
        assert!(app.session_history.open);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn input_with(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput { events, ..Default::default() }
    }

    fn key_event(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
    }

    fn press(key: egui::Key) -> egui::Event {
        key_event(key, true, egui::Modifiers::NONE)
    }

    /// Presses and releases the default leader, then `key`.
    fn leader_then(key: egui::Key) -> Vec<egui::Event> {
        let leader = Chord::default();
        vec![
            key_event(leader.key, true, leader.modifiers()),
            key_event(leader.key, false, leader.modifiers()),
            press(key),
            key_event(key, false, egui::Modifiers::NONE),
        ]
    }

    #[test]
    fn creating_workstream_keeps_add_session_above_workstream_overlay() {
        let mut app = app_with_data();
        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());

        let run_frame = |app: &mut LoomApp, input: egui::RawInput| {
            run_headless(&ctx, input, |ui| app.render(ui))
        };

        let add_sess_layer = egui::LayerId::new(
            egui::Order::Middle,
            egui::Id::unique(Some("Add Session")),
        );
        let ws_layer = egui::LayerId::new(
            egui::Order::Middle,
            egui::Id::unique("workstream_detail_overlay"),
        );

        // Open the New Workstream modal and render a frame.
        app.open_new_workstream(None);
        app.new_workstream.title = "My Workstream".into();
        app.new_workstream.cwd = "/tmp".into();
        let _ = run_frame(&mut app, egui::RawInput::default());

        // Case 1: Creating a workstream opens both the workstream overlay and Add Session;
        // Add Session must be on top of workstream_detail_overlay immediately.
        app.create_workstream_from_form();
        assert!(app.open_workstream_id.is_some());
        assert!(app.add_session.open);
        let _ = run_frame(&mut app, egui::RawInput::default());
        assert_eq!(
            ctx.memory(|m| m.areas().top_layer_id(egui::Order::Middle)),
            Some(add_sess_layer),
            "Add Session should be above workstream_detail_overlay on the first frame"
        );

        // Once Add Session closes, workstream_detail_overlay becomes the top Order::Middle layer
        // and clicking outside its modal card dismisses it.
        app.add_session.open = false;
        let _ = run_frame(&mut app, egui::RawInput::default());
        assert_eq!(
            ctx.memory(|m| m.areas().top_layer_id(egui::Order::Middle)),
            Some(ws_layer),
        );

        // Click in the top-left scrim outside the centered modal card.
        let scrim_pos = egui::pos2(4.0, 4.0);
        let mut press = egui::RawInput::default();
        press.events.push(egui::Event::PointerMoved(scrim_pos));
        press.events.push(egui::Event::PointerButton {
            pos: scrim_pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        let _ = run_frame(&mut app, press);
        let mut release = egui::RawInput::default();
        release.events.push(egui::Event::PointerMoved(scrim_pos));
        release.events.push(egui::Event::PointerButton {
            pos: scrim_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        let _ = run_frame(&mut app, release);
        assert!(
            app.open_workstream_id.is_none(),
            "clicking the scrim after closing Add Session should close the workstream modal"
        );

        // Case 2: Even if Add Session renders on Frame N before workstream_detail_overlay
        // appears on Frame N+1, Add Session requests a repaint and moves above
        // workstream_detail_overlay instead of staying trapped behind it.
        app.open_new_workstream(None);
        app.new_workstream.title = "Second Workstream".into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.take().expect("workstream opened");
        let _ = run_frame(&mut app, egui::RawInput::default());

        app.open_workstream_id = Some(wid);
        let out = run_frame(&mut app, egui::RawInput::default());
        if ctx.memory(|m| m.areas().top_layer_id(egui::Order::Middle)) != Some(add_sess_layer) {
            assert!(
                out.viewport_output
                    .values()
                    .any(|v| v.repaint_delay.is_zero()),
                "should request an immediate repaint when sub-modal is not yet on top"
            );
            let _ = run_frame(&mut app, egui::RawInput::default());
        }
        assert_eq!(
            ctx.memory(|m| m.areas().top_layer_id(egui::Order::Middle)),
            Some(add_sess_layer),
            "Add Session should stay above a previously-seen workstream_detail_overlay"
        );

        // Case 3: Workstream detail overlay stays above ticket detail overlay when no sub-modal is open.
        app.add_session.open = false;
        app.selected_ticket_id = Some("linear:1".into());
        let out = run_frame(&mut app, egui::RawInput::default());
        if ctx.memory(|m| m.areas().top_layer_id(egui::Order::Middle)) != Some(ws_layer) {
            assert!(
                out.viewport_output
                    .values()
                    .any(|v| v.repaint_delay.is_zero()),
                "should request an immediate repaint when workstream_detail_overlay is not yet on top"
            );
            let _ = run_frame(&mut app, egui::RawInput::default());
        }
        assert_eq!(
            ctx.memory(|m| m.areas().top_layer_id(egui::Order::Middle)),
            Some(ws_layer),
            "workstream_detail_overlay should stay above ticket_detail_overlay"
        );
    }

    #[test]
    fn session_fullscreen_toggles_and_falls_back() {
        let mut app = app_with_data();
        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        let frame = |app: &mut LoomApp, events: Vec<egui::Event>| {
            let _ = run_headless(&ctx, input_with(events), |ui| app.render(ui));
        };

        // Nothing to show: toggling is a no-op.
        app.toggle_session_fullscreen();
        assert!(!app.session_fullscreen);

        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let uid = app.open_workstream_id.clone().unwrap();
        app.skip_launch = true;
        app.add_session.use_worktree = false;
        app.create_session_from_form();
        let sid = app.selected_session_id.clone().unwrap();

        // Leader then f enters fullscreen and hides the workstream modal.
        frame(&mut app, leader_then(egui::Key::F));
        assert!(app.session_fullscreen);
        assert_eq!(app.fullscreen_session().map(|s| s.id.as_str()), Some(sid.as_str()));
        frame(&mut app, Vec::new());
        assert!(
            ctx.memory(|m| m.area_rect(egui::Id::unique("workstream_detail_overlay"))).is_none(),
            "workstream modal is hidden while a session is fullscreen"
        );

        // Escape and F11 belong to the session: they neither exit fullscreen
        // nor close the workstream.
        frame(&mut app, vec![press(egui::Key::Escape), press(egui::Key::F11)]);
        assert!(app.session_fullscreen);
        assert_eq!(app.open_workstream_id.as_deref(), Some(uid.as_str()));

        // Leader then f again returns to the workstream view.
        frame(&mut app, leader_then(egui::Key::F));
        assert!(!app.session_fullscreen);
        assert_eq!(app.open_workstream_id.as_deref(), Some(uid.as_str()));

        // Deleting the session drops out of fullscreen.
        app.toggle_session_fullscreen();
        app.delete_session(&sid);
        frame(&mut app, Vec::new());
        assert!(!app.session_fullscreen);

        // Closing the workstream clears it as well.
        app.session_fullscreen = true;
        app.close_workstream();
        assert!(!app.session_fullscreen);
    }

    #[test]
    fn modals_do_not_grow_horizontally() {
        let store = SqliteStore::open_in_memory().unwrap();
        for i in 1..=15 {
            store
                .upsert_ticket(&Ticket {
                    id: format!("linear:{i}"),
                    provider: "linear".into(),
                    external_id: Some(i.to_string()),
                    external_key: format!("DV-{i}"),
                    title: format!(
                        "Ticket {i} with a very long title that would otherwise stretch an unbounded modal window far beyond its intended width"
                    ),
                    description: "Details".into(),
                    status: "Todo".into(),
                    project: Some("DV".into()),
                    priority: None,
                    assignee: None,
                    labels: Vec::new(),
                    url: None,
                    updated_at: i as i64,
                    profile_id: DEFAULT_PROFILE_ID.into(),
                })
                .unwrap();
        }
        let mut app = LoomApp::with_store(store, egui::Context::default());
        app.open_new_workstream(Some("linear:1".into()));

        let assert_stable_width = |app: &mut LoomApp, title: &str, max_expected: f32, screen_w: f32| {
            let ctx = egui::Context::default();
            configure_theme(&ctx, &app.palette());
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(screen_w, 1000.0),
            ));

            let mut widths = Vec::new();
            for frame in 0..20 {
                let mut frame_input = input.clone();
                frame_input.time = Some(frame as f64 * 0.016);
                let _ = run_headless(&ctx, frame_input, |ui| {
                    let p = app.palette();
                    modals::render_modals(app, ui.ctx(), &p);
                });
                if let Some(rect) = ctx.memory(|m| m.area_rect(egui::Id::unique(Some(title)))) {
                    widths.push(rect.width());
                }
            }
            assert_eq!(widths.len(), 20, "{title}: expected 20 frames");
            let settled = widths[2];
            let last = *widths.last().unwrap();
            assert!(
                (last - settled).abs() < 1.0 && last <= max_expected,
                "{title}: width drifted or exceeded {max_expected}: {widths:?}"
            );
        };

        // New Workstream of Work (preferred inner width 520 + 34 frame/margin = 554).
        assert_stable_width(&mut app, "New Workstream of Work", 560.0, 1600.0);
        // Narrow viewport clamps cleanly below viewport width.
        assert_stable_width(&mut app, "New Workstream of Work", 400.0, 400.0);
        app.new_workstream.open = false;

        // Attach Ticket (preferred inner width 480 + 34 = 514).
        app.attach_form.open = true;
        app.attach_form.workstream_id = "workstream-1".into();
        assert_stable_width(&mut app, "Attach Ticket", 520.0, 1600.0);
        app.attach_form.open = false;

        // Add SSH Host (preferred inner width 480 + 34 = 514).
        app.open_add_host();
        assert_stable_width(&mut app, "Add SSH Host", 520.0, 1600.0);
        assert_stable_width(&mut app, "Add SSH Host", 400.0, 400.0);
        app.add_host.open = false;
    }

    #[test]
    fn add_ssh_host_modal_closes_with_the_leader_and_resets_on_reopen() {
        let mut app = app_with_data();
        app.open_add_host();
        app.add_host.name = "devbox".into();
        app.add_ssh_host();
        assert!(app.add_host.open);
        assert!(app.add_host.error.is_some());

        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        let _ = run_headless(&ctx, input_with(vec![press(egui::Key::Escape)]), |ui| app.render(ui));
        assert!(app.add_host.open, "Escape means nothing to Loom");
        let _ = run_headless(&ctx, input_with(leader_then(egui::Key::Q)), |ui| app.render(ui));
        assert!(!app.add_host.open);
        assert!(app.add_host.error.is_none());

        app.open_add_host();
        assert!(app.add_host.open);
        assert!(app.add_host.name.is_empty());
        assert!(app.add_host.uri.is_empty());
        assert!(app.add_host.repo_root.is_empty());
    }

    #[test]
    fn graph_drag_moves_workstream_and_session_and_persists() {
        let mut app = app_with_data();
        app.skip_launch = true;

        // Create a workstream with one session.
        app.open_new_workstream(None);
        app.new_workstream.title = "Workstream A".into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().unwrap();
        app.add_session.use_worktree = false;
        app.create_session_from_form();
        let sid = app.workstream_sessions(&wid)[0].id.clone();
        app.close_workstream();
        app.tab = Tab::Graph;

        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1200.0, 800.0));
        let mut time = 0.0_f64;

        let mut run_frame = |app: &mut LoomApp, events: Vec<egui::Event>| {
            time += 0.016;
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = run_headless(&ctx, input, |ui| {
                let p = app.palette();
                egui::CentralPanel::default().show(ui, |ui| render_tab(app, ui, &p));
            });
        };

        // Initial render so graph fits and widget rects are registered.
        run_frame(&mut app, vec![]);

        let initial_layout = loom_core::layout::layout_with_positions(
            &app.active_workstreams(),
            &app.active_sessions(),
            &app.workstream_links,
            &app.graph_positions,
        );
        let hub_world = initial_layout.hubs[0].center;
        let sat_world = initial_layout.satellites[0].center;
        let zoom = app.graph_zoom;
        let pan = app.graph_pan;
        let to_screen = |pt: [f32; 2]| {
            egui::pos2(
                screen.min.x + pan.x + pt[0] * zoom,
                screen.min.y + pan.y + pt[1] * zoom,
            )
        };

        // Drag the hub by (+60, +40) screen pixels.
        let hub_start = to_screen(hub_world);
        let hub_end = hub_start + egui::vec2(60.0, 40.0);
        run_frame(&mut app, vec![egui::Event::PointerMoved(hub_start)]);
        run_frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: hub_start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        run_frame(&mut app, vec![egui::Event::PointerMoved(hub_end)]);
        run_frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: hub_end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        let moved_hub = app
            .graph_positions
            .hubs
            .get(&wid)
            .copied()
            .expect("hub position saved after drag");
        assert!(
            (moved_hub[0] - (hub_world[0] + 60.0 / zoom)).abs() < 2.0,
            "expected hub x near {}, got {}",
            hub_world[0] + 60.0 / zoom,
            moved_hub[0]
        );
        assert!(
            (moved_hub[1] - (hub_world[1] + 40.0 / zoom)).abs() < 2.0,
            "expected hub y near {}, got {}",
            hub_world[1] + 40.0 / zoom,
            moved_hub[1]
        );
        assert!(app.graph_node_drag.is_none());

        // Render one frame so satellite rect updates to its new position alongside the moved hub.
        run_frame(&mut app, vec![]);
        let sat_start = to_screen([
            sat_world[0] + (moved_hub[0] - hub_world[0]),
            sat_world[1] + (moved_hub[1] - hub_world[1]),
        ]);
        let sat_end = sat_start + egui::vec2(-30.0, 50.0);
        run_frame(&mut app, vec![egui::Event::PointerMoved(sat_start)]);
        run_frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: sat_start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        run_frame(&mut app, vec![egui::Event::PointerMoved(sat_end)]);
        run_frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: sat_end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        let saved_sat = app
            .graph_positions
            .satellites
            .get(&sid)
            .copied()
            .expect("satellite offset saved after drag");
        let expected_dx = (sat_world[0] - hub_world[0]) - 30.0 / zoom;
        let expected_dy = (sat_world[1] - hub_world[1]) + 50.0 / zoom;
        assert!(
            (saved_sat[0] - expected_dx).abs() < 2.0 && (saved_sat[1] - expected_dy).abs() < 2.0,
            "expected sat offset near ({expected_dx}, {expected_dy}), got {saved_sat:?}"
        );

        // Positions persist across reload.
        app.graph_positions = loom_core::layout::GraphPositions::default();
        app.reload();
        assert_eq!(app.graph_positions.hubs.get(&wid), Some(&moved_hub));
        assert_eq!(app.graph_positions.satellites.get(&sid), Some(&saved_sat));

        // Reset clears custom positions in memory and store.
        app.reset_graph_positions();
        assert!(app.graph_positions.is_empty());
        assert!(app.store.load_graph_positions().unwrap().is_empty());
    }

    #[test]
    fn workstream_session_list_close_button_and_selection_fallback() {
        let mut app = app_with_data();
        app.skip_launch = true;

        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().expect("workstream opened");

        // Create three sessions, including one with a very long title to verify truncation
        // does not push the close button out of the rail.
        for title in [
            "First session",
            "Second session with an exceedingly long title that must truncate before the close button",
            "Third session",
        ] {
            app.open_add_session(&wid);
            app.add_session.title = title.into();
            app.add_session.use_worktree = false;
            app.create_session_from_form();
        }
        let sessions = app.workstream_sessions(&wid);
        assert_eq!(sessions.len(), 3);
        let (s0, s1, s2) = (
            sessions[0].id.clone(),
            sessions[1].id.clone(),
            sessions[2].id.clone(),
        );
        app.select_session(&s0);

        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 800.0));

        // Render the full unit modal for a couple frames to ensure no panics or layout errors.
        let run_modal_frame = |app: &mut LoomApp, time: f64| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                ..Default::default()
            };
            let _ = run_headless(&ctx, input, |ui| {
                let p = app.palette();
                modals::render_modals(app, ui.ctx(), &p);
            });
        };
        run_modal_frame(&mut app, 0.0);
        run_modal_frame(&mut app, 0.016);

        // Direct test of session card layout and hit targets:
        // - close button stays inside the card and rail even with a very long title
        // - clicking the card body returns Select(s1)
        // - clicking the close button returns Close(s1) without changing selection
        let list_ctx = egui::Context::default();
        configure_theme(&list_ctx, &app.palette());
        let list_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(240.0, 400.0));
        let run_list = |events: Vec<egui::Event>, time: f64| {
            let input = egui::RawInput {
                screen_rect: Some(list_rect),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut act = None;
            let mut rects = Vec::new();
            let _ = run_headless(&list_ctx, input, |ui| {
                let p = app.palette();
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin::same(12)))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for sess in &sessions {
                                let (card_act, card_rect, close_rect) =
                                    crate::views::chats::render_session_card(&app, ui, &p, sess);
                                if card_act.is_some() {
                                    act = card_act;
                                }
                                rects.push((card_rect, close_rect));
                                ui.add_space(6.0);
                            }
                        });
                    });
            });
            (act, rects)
        };

        // Settle layout and verify every session card has a visible close button inside its bounds.
        let _ = run_list(Vec::new(), 0.0);
        let (_, rects) = run_list(Vec::new(), 0.016);
        assert_eq!(rects.len(), 3);
        for (idx, (card_rect, close_rect)) in rects.iter().enumerate() {
            assert!(
                close_rect.width() >= 20.0 && close_rect.height() >= 20.0,
                "card {idx}: close button too small: {close_rect:?}"
            );
            assert!(
                card_rect.contains_rect(*close_rect),
                "card {idx}: close button {close_rect:?} outside card {card_rect:?}"
            );
            assert!(
                list_rect.contains_rect(*close_rect),
                "card {idx}: close button {close_rect:?} clipped outside rail {list_rect:?}"
            );
        }

        let (s1_card_rect, s1_close_rect) = rects[1];

        // Click the left body of Card 2 -> should select s1.
        let body_pos = egui::pos2(s1_card_rect.left() + 30.0, s1_card_rect.center().y);
        let _ = run_list(vec![egui::Event::PointerMoved(body_pos)], 0.032);
        let _ = run_list(
            vec![egui::Event::PointerButton {
                pos: body_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            0.048,
        );
        let (select_action, _) = run_list(
            vec![egui::Event::PointerButton {
                pos: body_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            0.064,
        );
        assert_eq!(
            select_action,
            Some(crate::views::chats::SessionListAction::Select(s1.clone())),
            "expected Select({s1}), got {select_action:?}"
        );

        // Click the close button on Card 2 -> should request Close(s1).
        let close_pos = s1_close_rect.center();
        let _ = run_list(vec![egui::Event::PointerMoved(close_pos)], 0.080);
        let _ = run_list(
            vec![egui::Event::PointerButton {
                pos: close_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            0.096,
        );
        let (close_action, _) = run_list(
            vec![egui::Event::PointerButton {
                pos: close_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            0.112,
        );
        assert_eq!(
            close_action,
            Some(crate::views::chats::SessionListAction::Archive(s1.clone())),
            "expected Archive({s1}) on long-titled card, got {close_action:?}"
        );
        // Clicking close did not change selected_session_id (still s0).
        assert_eq!(app.selected_session_id.as_deref(), Some(s0.as_str()));

        // Deleting a non-selected session keeps current selection.
        app.delete_session(&s1);
        assert_eq!(app.workstream_sessions(&wid).len(), 2);
        assert_eq!(app.selected_session_id.as_deref(), Some(s0.as_str()));

        // Deleting the selected session falls back to the remaining sibling.
        app.delete_session(&s0);
        assert_eq!(app.workstream_sessions(&wid).len(), 1);
        assert_eq!(app.selected_session_id.as_deref(), Some(s2.as_str()));

        // Deleting the last session clears selection.
        app.delete_session(&s2);
        assert!(app.workstream_sessions(&wid).is_empty());
        assert!(app.selected_session_id.is_none());
    }

    #[test]
    fn unseen_idle_tracks_finished_work_until_opened() {
        let mut app = app_with_data();
        app.skip_launch = true;
        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().expect("workstream opened");
        for title in ["Alpha", "Beta"] {
            app.open_add_session(&wid);
            app.add_session.title = title.into();
            app.add_session.use_worktree = false;
            app.create_session_from_form();
        }
        let ids: Vec<String> = app.workstream_sessions(&wid).into_iter().map(|s| s.id).collect();
        let (a, b) = (ids[0].clone(), ids[1].clone());
        app.close_workstream();

        let set_status = |app: &mut LoomApp, sid: &str, status: SessionStatus| {
            let mut s = app.session(sid).cloned().unwrap();
            s.status = status;
            app.store.upsert_session(&s).unwrap();
            app.reload();
        };

        // Idle without having worked (a fresh shell, a reattach) isn't news.
        set_status(&mut app, &a, SessionStatus::Idle);
        assert!(!app.is_unseen_idle(&a));

        // Working -> idle off screen raises the bubble, on both sessions.
        set_status(&mut app, &a, SessionStatus::Working);
        set_status(&mut app, &b, SessionStatus::Working);
        set_status(&mut app, &a, SessionStatus::Idle);
        set_status(&mut app, &b, SessionStatus::Idle);
        assert!(app.is_unseen_idle(&a) && app.is_unseen_idle(&b));
        assert_eq!(app.unseen_idle_count(&wid), 2);
        render_all(&mut app);

        // Repeated idle reports keep it; working again drops it.
        set_status(&mut app, &b, SessionStatus::Idle);
        assert!(app.is_unseen_idle(&b));
        set_status(&mut app, &b, SessionStatus::Working);
        assert!(!app.is_unseen_idle(&b));
        assert_eq!(app.unseen_idle_count(&wid), 1);

        // Opening the session clears it.
        app.open_workstream(&wid, Some(&a));
        assert!(!app.is_unseen_idle(&a));
        assert_eq!(app.unseen_idle_count(&wid), 0);
        render_all(&mut app);

        // The session on screen only clears while the window has focus.
        app.unseen_idle.insert(a.clone());
        app.mark_open_session_seen(false);
        assert!(app.is_unseen_idle(&a));
        app.mark_open_session_seen(true);
        assert!(!app.is_unseen_idle(&a));

        // Archived sessions don't count toward the workstream's bubble.
        app.unseen_idle.insert(a.clone());
        app.close_workstream();
        app.archive_session(&a);
        assert_eq!(app.unseen_idle_count(&wid), 0);
    }

    #[test]
    fn update_unseen_idle_drops_deleted_and_busy_sessions() {
        let mk = |id: &str, status: SessionStatus| Session {
            id: id.into(),
            workstream_id: "w".into(),
            host_id: "local".into(),
            title: id.into(),
            status,
            rex_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            archived_at: None,
            muted: false,
            agent_session: None,
            created_at: 0,
            updated_at: 0,
        };
        let mut unseen = HashSet::new();
        let before = vec![mk("a", SessionStatus::NeedsYou), mk("b", SessionStatus::Working), mk("c", SessionStatus::Finished)];
        let after = vec![mk("a", SessionStatus::Idle), mk("b", SessionStatus::Idle), mk("c", SessionStatus::Idle)];
        update_unseen_idle(&mut unseen, &before, &after);
        assert_eq!(unseen, HashSet::from(["a".to_string(), "b".to_string()]), "only running sessions that finished work");

        let gone = vec![mk("a", SessionStatus::NeedsYou)];
        update_unseen_idle(&mut unseen, &after, &gone);
        assert!(unseen.is_empty());
    }

    #[test]
    fn archiving_hides_session_and_restore_brings_it_back() {
        let mut app = app_with_data();
        app.skip_launch = true;
        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().expect("workstream opened");
        for title in ["Alpha", "Beta", "Gamma"] {
            app.open_add_session(&wid);
            app.add_session.title = title.into();
            app.add_session.use_worktree = false;
            app.create_session_from_form();
        }
        let ids: Vec<String> = app.workstream_sessions(&wid).into_iter().map(|s| s.id).collect();
        let (a, b, c) = (ids[0].clone(), ids[1].clone(), ids[2].clone());
        app.select_session(&b);

        // Archiving the selected (idle, not running) session hides it right away
        // and moves selection to the next visible sibling.
        app.request_archive_session(&b);
        assert!(app.pending_archive_session_id.is_none(), "idle sessions archive without a prompt");
        assert!(app.session(&b).unwrap().is_archived());
        let visible: Vec<String> =
            app.visible_workstream_sessions(&wid).into_iter().map(|s| s.id).collect();
        assert_eq!(visible, vec![a.clone(), c.clone()]);
        assert_eq!(app.workstream_sessions(&wid).len(), 3, "archived sessions are kept");
        assert_eq!(app.selected_session_id.as_deref(), Some(c.as_str()));
        assert!(!app.active_sessions().iter().any(|s| s.id == b), "hidden from graph/inbox");

        // Archive state survives a reload from the store.
        app.reload();
        assert!(app.session(&b).unwrap().is_archived());

        // A status update (upsert) must not un-archive the session.
        let mut sess = app.session(&b).cloned().unwrap();
        sess.archived_at = None;
        sess.title = "Beta renamed".into();
        app.store.upsert_session(&sess).unwrap();
        app.reload();
        assert!(app.session(&b).unwrap().is_archived());

        // Opening the workstream defaults to the last *visible* session.
        app.archive_session(&c);
        app.close_workstream();
        app.selected_session_id = None;
        app.open_workstream(&wid, None);
        assert_eq!(app.selected_session_id.as_deref(), Some(a.as_str()));

        // Archiving the last visible session clears selection.
        app.archive_session(&a);
        assert!(app.visible_workstream_sessions(&wid).is_empty());
        assert!(app.selected_session_id.is_none());

        // The rail renders with everything archived, collapsed and expanded.
        render_all(&mut app);
        app.show_archived_sessions = true;
        render_all(&mut app);

        // Restoring brings it back.
        app.restore_session(&b);
        assert!(!app.session(&b).unwrap().is_archived());
        assert_eq!(app.visible_workstream_sessions(&wid).len(), 1);
        assert!(app.active_sessions().iter().any(|s| s.id == b));
    }

    #[test]
    fn restoring_resumes_the_recorded_agent_session_or_opens_a_terminal() {
        use loom_core::agent::AgentSession;

        let mut app = app_with_data();
        app.skip_launch = true;
        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().unwrap();
        for title in ["Agent", "Shell"] {
            app.open_add_session(&wid);
            app.add_session.title = title.into();
            app.add_session.use_worktree = false;
            app.create_session_from_form();
        }
        let ids: Vec<String> = app.workstream_sessions(&wid).into_iter().map(|s| s.id).collect();
        let (agent_sid, shell_sid) = (ids[0].clone(), ids[1].clone());

        // Recorded in the background (by the session manager) after the UI
        // last reloaded: restore must still see it.
        let agent = AgentSession { agent: HistoryAgent::OpenCode, id: "ses_abc".into() };
        app.archive_session(&agent_sid);
        app.store.set_session_agent(&agent_sid, Some(&agent)).unwrap();
        app.last_launched_argv = None;
        app.restore_session(&agent_sid);
        assert!(!app.session(&agent_sid).unwrap().is_archived());
        assert_eq!(app.selected_session_id.as_deref(), Some(agent_sid.as_str()));
        assert_eq!(
            app.last_launched_argv.as_deref(),
            Some(["opencode", "--session", "ses_abc"].map(String::from).as_slice())
        );

        // No recorded agent session: a blank terminal, no guessing.
        app.archive_session(&shell_sid);
        app.last_launched_argv = None;
        app.restore_session(&shell_sid);
        assert_eq!(app.last_launched_argv.as_deref(), Some(&[][..]));

        let shell = app.session(&shell_sid).unwrap().clone();
        assert_eq!(crate::views::chats::restore_hint(&shell), "Restore and open a terminal");
        assert_eq!(
            crate::views::chats::restore_hint(&app.session(&agent_sid).unwrap().clone()),
            "Restore and resume its OpenCode session"
        );
    }

    #[test]
    fn archived_session_rail_shows_restore_action_and_toggle() {
        let mut app = app_with_data();
        app.skip_launch = true;
        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().unwrap();
        for title in ["Keep", "Done"] {
            app.open_add_session(&wid);
            app.add_session.title = title.into();
            app.add_session.use_worktree = false;
            app.create_session_from_form();
        }
        let done = app.workstream_sessions(&wid)[1].id.clone();
        app.archive_session(&done);
        let (archived, visible): (Vec<Session>, Vec<Session>) =
            app.workstream_sessions(&wid).into_iter().partition(|s| s.is_archived());
        assert_eq!((visible.len(), archived.len()), (1, 1));

        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        // The restore glyph must exist in the configured fonts, or it renders as a box.
        let _ = run_headless(&ctx, egui::RawInput::default(), |_| {});
        assert!(
            ctx.fonts_mut(|f| f.has_glyphs(&egui::FontId::proportional(14.0), "↺×⏵⏷")),
            "rail glyphs missing from fonts"
        );

        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(240.0, 400.0));
        let run = |app: &LoomApp, events: Vec<egui::Event>, time: f64| {
            let mut out = (None, Vec::new());
            let _ = run_headless(&ctx, 
                egui::RawInput {
                    screen_rect: Some(rect),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let p = app.palette();
                    egui::CentralPanel::default().show(ui, |ui| {
                        // Render cards directly so their button rects are observable.
                        for sess in visible.iter().chain(archived.iter()) {
                            let (act, _, btn) =
                                crate::views::chats::render_session_card(app, ui, &p, sess);
                            if act.is_some() {
                                out.0 = act;
                            }
                            out.1.push(btn);
                        }
                    });
                },
            );
            out
        };
        let click = |app: &LoomApp, pos: egui::Pos2, t: f64| {
            let _ = run(app, vec![egui::Event::PointerMoved(pos)], t);
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let _ = run(app, vec![press(true)], t + 0.016);
            run(app, vec![press(false)], t + 0.032).0
        };
        let _ = run(&app, Vec::new(), 0.0);
        let (_, btns) = run(&app, Vec::new(), 0.016);
        assert_eq!(
            click(&app, btns[0].center(), 0.1),
            Some(crate::views::chats::SessionListAction::Archive(visible[0].id.clone()))
        );
        assert_eq!(
            click(&app, btns[1].center(), 0.3),
            Some(crate::views::chats::SessionListAction::Restore(done.clone()))
        );

        // The "Archived (N)" toggle is a clickable row.
        let p = app.palette();
        let toggle = |events: Vec<egui::Event>, t: f64| {
            let mut out = (false, egui::Rect::NOTHING);
            let _ = run_headless(&ctx, 
                egui::RawInput {
                    screen_rect: Some(rect),
                    time: Some(t),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let r = crate::views::chats::render_archived_toggle(&app, ui, &p, 1);
                        out = (r.clicked(), r.rect);
                    });
                },
            );
            out
        };
        let _ = toggle(Vec::new(), 1.0);
        let (_, toggle_rect) = toggle(Vec::new(), 1.016);
        let pos = toggle_rect.center();
        let _ = toggle(vec![egui::Event::PointerMoved(pos)], 1.05);
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = toggle(vec![press(true)], 1.07);
        let (clicked, _) = toggle(vec![press(false)], 1.09);
        assert!(clicked, "Archived toggle should be clickable");

        // The full list renders with the section collapsed and expanded.
        for show in [false, true] {
            app.show_archived_sessions = show;
            let _ = run_headless(&ctx, 
                egui::RawInput { screen_rect: Some(rect), ..Default::default() },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = crate::views::chats::render_session_list(
                            &app, ui, &p, &visible, &archived,
                        );
                    });
                },
            );
        }
    }

    /// Every text run painted in a frame, with its on-screen rect.
    fn painted_texts(out: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
        fn walk(shape: &egui::Shape, acc: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::Shape::Text(t) => {
                    acc.push((t.galley.text().to_string(), t.visual_bounding_rect()))
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, acc)),
                _ => {}
            }
        }
        let mut acc = Vec::new();
        for clipped in &out.shapes {
            walk(&clipped.shape, &mut acc);
        }
        acc
    }

    #[test]
    fn open_session_shows_and_resolves_its_pending_questions() {
        let mut app = app_with_data();
        app.skip_launch = true;
        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().unwrap();
        for title in ["Asker", "Other"] {
            app.open_add_session(&wid);
            app.add_session.title = title.into();
            app.add_session.use_worktree = false;
            app.create_session_from_form();
        }
        let ids: Vec<String> = app.workstream_sessions(&wid).into_iter().map(|s| s.id).collect();
        let (asker, other) = (ids[0].clone(), ids[1].clone());

        let now = Utc::now().timestamp();
        let question = |id: &str, sid: &str, prompt: &str| Question {
            id: id.into(),
            session_id: sid.into(),
            workstream_id: wid.clone(),
            prompt: prompt.into(),
            context: "Some context".into(),
            options: vec![loom_core::models::QuestionOption {
                id: "a".into(),
                label: "Option A".into(),
                description: String::new(),
                recommended: true,
            }],
            multi_select: false,
            allow_custom: true,
            status: QuestionStatus::Pending,
            answer: None,
            created_at: now,
            answered_at: None,
        };
        app.store.insert_question(&question("q-1", &asker, "Which auth provider?")).unwrap();
        app.store.insert_question(&question("q-2", &asker, "Run migrations?")).unwrap();
        app.store.insert_question(&question("q-3", &other, "Unrelated question")).unwrap();
        app.reload();

        let mine: Vec<String> = app.session_questions(&asker).into_iter().map(|q| q.id).collect();
        assert_eq!(mine, vec!["q-1", "q-2"]);
        assert!(app.has_pending_question(&other));

        app.open_workstream(&wid, Some(&asker));
        assert!(app.has_active_question_modal());
        assert!(app.has_sub_modal());

        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 900.0));
        let frame = |app: &mut LoomApp, events: Vec<egui::Event>, time: f64| {
            let out = run_headless(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(rect),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| app.render(ui),
            );
            painted_texts(&out)
        };
        let has = |texts: &[(String, egui::Rect)], s: &str| texts.iter().any(|(t, _)| t == s);

        let _ = frame(&mut app, Vec::new(), 0.0);
        let texts = frame(&mut app, Vec::new(), 0.016);
        assert!(has(&texts, "Which auth provider?"), "open session shows its question modal");
        assert!(has(&texts, "Run migrations?"));
        assert!(!has(&texts, "Unrelated question"), "other sessions' questions stay out");
        assert!(!has(&texts, "Open Session ↗"), "no link to the session you're already in");
        assert!(
            ctx.memory(|m| m.areas().top_layer_id(egui::Order::Foreground)).is_some(),
            "question modal renders on the foreground layer above the session"
        );

        let find = |texts: &[(String, egui::Rect)], s: &str| {
            texts
                .iter()
                .find(|(t, _)| t == s)
                .map(|(_, r)| r.center())
                .unwrap_or_else(|| panic!("no {s:?} painted"))
        };
        let t = std::cell::Cell::new(0.1_f64);
        let next_t = |dt: f64| {
            let v = t.get() + dt;
            t.set(v);
            v
        };
        let click = |app: &mut LoomApp, pos: egui::Pos2| {
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let _ = frame(app, vec![egui::Event::PointerMoved(pos)], next_t(0.016));
            let _ = frame(app, vec![press(true)], next_t(0.016));
            let _ = frame(app, vec![press(false)], next_t(0.016));
            frame(app, Vec::new(), next_t(0.1))
        };

        // Hiding keeps the question pending and its draft, collapses it to a bar,
        // and leaves the other question in the modal.
        app.question_drafts.entry("q-1".into()).or_default().custom_text = "half-typed".into();
        let texts = click(&mut app, find(&texts, "Hide"));
        assert!(app.collapsed_questions.contains("q-1"));
        assert!(!app.collapsed_questions.contains("q-2"));
        assert_eq!(app.session_questions(&asker).len(), 2, "hiding doesn't resolve it");
        assert!(has(&texts, "Which auth provider?"), "the collapsed bar still names it");
        assert!(has(&texts, "Show"));
        assert_eq!(
            texts.iter().filter(|(t, _)| t == "Send Answer").count(),
            1,
            "only the other question's form remains in the modal"
        );

        // Leader close hides the remaining modal question without closing the workstream.
        app.close_top();
        assert!(app.collapsed_questions.contains("q-2"));
        assert!(!app.has_active_question_modal());
        assert_eq!(app.open_workstream_id.as_deref(), Some(wid.as_str()));

        // Hidden questions stay collapsed across reloads, and Show pops the modal back up
        // with the draft intact.
        app.reload();
        assert!(app.collapsed_questions.contains("q-1"));
        let texts = frame(&mut app, Vec::new(), next_t(0.1));
        let texts = click(&mut app, find(&texts, "Show"));
        assert!(!app.collapsed_questions.contains("q-1"));
        assert!(app.has_active_question_modal());
        assert!(has(&texts, "Some context"), "the modal is back");
        assert!(has(&texts, "half-typed"));

        // Clicking the backdrop scrim outside the modal hides it again.
        let texts = click(&mut app, egui::pos2(10.0, 10.0));
        assert!(app.collapsed_questions.contains("q-1"));
        assert!(!app.has_active_question_modal());

        // Bring q-1 back and dismiss it from the modal.
        let texts = click(&mut app, find(&texts, "Show"));
        let _ = click(&mut app, find(&texts, "Dismiss"));
        let mine: Vec<String> = app.session_questions(&asker).into_iter().map(|q| q.id).collect();
        assert_eq!(mine, vec!["q-2"]);
        assert_eq!(
            app.store.get_question("q-1").unwrap().unwrap().status,
            QuestionStatus::Dismissed
        );

        // Answering the last one clears the collapsed bar and modal state.
        app.submit_question_answer("q-2", vec!["a".into()], None);
        let texts = frame(&mut app, Vec::new(), 10.0);
        assert!(!has(&texts, "Run migrations?"));
        assert!(app.session_questions(&asker).is_empty());
        assert!(!app.has_active_question_modal());

        // The rail and every tab still render with a question pending elsewhere.
        app.open_workstream(&wid, Some(&asker));
        render_all(&mut app);
    }

    #[test]
    fn switching_between_dark_light_and_omarchy_themes_updates_visuals_and_persists() {
        let mut app = app_with_data();
        let dir = std::env::temp_dir().join(format!("loom-app-theme-{}", uuid::Uuid::new_v4()));
        let cfg_path = dir.join("theme.json");
        app.theme_cfg_path = Some(cfg_path.clone());

        let ctx = egui::Context::default();
        let render_frame = |app: &mut LoomApp| {
            let _ = run_headless(&ctx, egui::RawInput::default(), |ui| app.render(ui));
        };

        // Dark mode
        app.set_theme_mode(ThemeMode::Dark);
        render_frame(&mut app);
        assert!(!app.palette().is_light);
        assert!(ctx.global_style().visuals.dark_mode);
        assert_eq!(ThemeSettings::load(&cfg_path).mode, Some(ThemeMode::Dark));

        // Light mode
        app.set_theme_mode(ThemeMode::Light);
        render_frame(&mut app);
        assert!(app.palette().is_light);
        assert!(!ctx.global_style().visuals.dark_mode);
        assert_eq!(ThemeSettings::load(&cfg_path).mode, Some(ThemeMode::Light));
        render_all(&mut app);

        // Omarchy theme loaded from a synthetic current/ directory (both light and dark)
        let omarchy_dir = dir.join("omarchy-current");
        let theme_dir = omarchy_dir.join("theme");
        std::fs::create_dir_all(&theme_dir).unwrap();
        std::fs::write(omarchy_dir.join("theme.name"), "catppuccin-latte\n").unwrap();
        std::fs::write(
            theme_dir.join("colors.toml"),
            r##"
mode = "light"
accent = "#1e66f5"
background = "#eff1f5"
dark_background = "#e3e4e8"
foreground = "#4c4f69"
red = "#d20f39"
green = "#40a02b"
yellow = "#df8e1d"
orange = "#d84e2b"
blue = "#1e66f5"
cyan = "#179299"
magenta = "#ea76cb"
"##,
        )
        .unwrap();

        let loaded = crate::omarchy::load_omarchy_theme_from_current_dir(&omarchy_dir)
            .expect("loaded synthetic omarchy theme");
        app.theme = ResolvedTheme::from_omarchy(&loaded);
        app.theme_dirty = true;
        render_frame(&mut app);
        assert!(app.palette().is_light);
        assert!(!ctx.global_style().visuals.dark_mode);
        assert_eq!(app.theme.display_name, "Catppuccin Latte");
        assert_eq!(
            app.palette().term_bg,
            egui::Color32::from_rgb(0xef, 0xf1, 0xf5)
        );
        render_all(&mut app);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_history_filters_reopens_and_jumps_to_open_session() {
        let mut app = app_with_data();
        app.skip_launch = true;
        app.skip_history_fetch = true;

        app.add_host.name = "devbox".into();
        app.add_host.uri = "tim@agent-server".into();
        app.add_ssh_host();

        app.open_session_history();
        assert!(app.session_history.open);
        assert!(app.has_sub_modal());
        let generation = app.session_history.generation;

        app.apply_history_loaded(
            generation,
            "local".into(),
            Ok(vec![
                HistorySession {
                    agent: HistoryAgent::Claude,
                    id: "claude-1".into(),
                    title: "Directory field file selector".into(),
                    dir: "/home/tim/Projects/loom/.loom-worktrees/bd89b17a-69c02177".into(),
                    time_ms: 2000,
                },
                HistorySession {
                    agent: HistoryAgent::Antigravity,
                    id: "agy-1".into(),
                    title: "Arch Linux CI packaging".into(),
                    dir: "/home/tim/Projects/bible-app".into(),
                    time_ms: 1000,
                },
            ]),
        );
        app.apply_history_loaded(
            generation,
            "ssh:devbox".into(),
            Ok(vec![HistorySession {
                agent: HistoryAgent::OpenCode,
                id: "ses_remote_1".into(),
                title: "Restoring archived session contents".into(),
                dir: "/home/tim/Projects/loom".into(),
                time_ms: 3000,
            }]),
        );

        // Newest first across hosts.
        let (rows, total) = app.filtered_history_rows();
        assert_eq!(total, 3);
        assert_eq!(rows[0].session.id, "ses_remote_1");
        assert_eq!(rows[1].session.id, "claude-1");
        assert_eq!(rows[2].session.id, "agy-1");

        // Host filter + query filter + harness filter.
        app.session_history.host_filter = Some("ssh:devbox".into());
        assert_eq!(app.filtered_history_rows().0.len(), 1);
        app.session_history.host_filter = None;

        app.session_history.agent_filter = Some(HistoryAgent::Antigravity);
        assert_eq!(app.filtered_history_rows().0[0].session.id, "agy-1");
        app.session_history.agent_filter = None;

        app.session_history.query = "loom directory".into();
        let (q_rows, _) = app.filtered_history_rows();
        assert_eq!(q_rows.len(), 1);
        assert_eq!(q_rows[0].session.id, "claude-1");
        app.session_history.query.clear();

        // Reopen remote OpenCode session: creates one-off workstream "loom" and launches resume argv.
        let remote_entry = rows[0].session.clone();
        app.reopen_history_session("ssh:devbox", &remote_entry);
        assert!(!app.session_history.open);
        assert_eq!(
            app.last_launched_argv.as_deref(),
            Some(&["opencode".to_string(), "--session".to_string(), "ses_remote_1".to_string()][..])
        );
        let ws_id = app.open_workstream_id.clone().expect("opened workstream");
        let sess_id = app.selected_session_id.clone().expect("selected session");
        assert_eq!(app.workstream(&ws_id).unwrap().title, "loom");
        assert_eq!(app.session(&sess_id).unwrap().host_id, "ssh:devbox");
        assert_eq!(app.session(&sess_id).unwrap().cwd, "/home/tim/Projects/loom");

        // History now shows that session as "open"; reopening jumps to it without duplicating.
        app.open_session_history();
        let (rows, _) = app.filtered_history_rows();
        assert_eq!(rows[0].open_session_id.as_deref(), Some(sess_id.as_str()));
        app.close_workstream();
        app.last_launched_argv = None;
        app.reopen_history_session("ssh:devbox", &remote_entry);
        assert_eq!(app.selected_session_id.as_deref(), Some(sess_id.as_str()));
        assert_eq!(app.sessions.len(), 1);
        assert!(app.last_launched_argv.is_none());

        // Archiving the session makes it show up under the Archived filter.
        app.archive_session(&sess_id);
        app.open_session_history();
        app.session_history.archived_only = true;
        let (arch_rows, _) = app.filtered_history_rows();
        assert_eq!(arch_rows.len(), 1);
        assert_eq!(arch_rows[0].session.id, "ses_remote_1");
        assert!(arch_rows[0].archived_in_loom);
        app.session_history.archived_only = false;

        // Reopening a local Claude session whose path is under `.loom-worktrees/` strips the
        // worktree suffix for the workstream title and keeps the exact session cwd.
        let claude_entry = HistorySession {
            agent: HistoryAgent::Claude,
            id: "claude-1".into(),
            title: "Directory field file selector".into(),
            dir: "/home/tim/Projects/loom/.loom-worktrees/bd89b17a-69c02177".into(),
            time_ms: 2000,
        };
        app.reopen_history_session("local", &claude_entry);
        let local_ws_id = app.open_workstream_id.clone().unwrap();
        let local_sid = app.selected_session_id.clone().unwrap();
        assert_eq!(app.workstream(&local_ws_id).unwrap().title, "loom");
        assert_eq!(
            app.workstream(&local_ws_id).unwrap().default_cwd,
            "/home/tim/Projects/loom"
        );
        assert_eq!(
            app.session(&local_sid).unwrap().cwd,
            "/home/tim/Projects/loom/.loom-worktrees/bd89b17a-69c02177"
        );
        assert_eq!(
            app.last_launched_argv.as_deref(),
            Some(&["claude".to_string(), "--resume".to_string(), "claude-1".to_string()][..])
        );

        // Reopening another local session in the same repo reuses the existing active workstream.
        let second_local = HistorySession {
            agent: HistoryAgent::Antigravity,
            id: "agy-2".into(),
            title: "Follow-up polish".into(),
            dir: "/home/tim/Projects/loom".into(),
            time_ms: 2500,
        };
        app.reopen_history_session("local", &second_local);
        assert_eq!(app.open_workstream_id.as_deref(), Some(local_ws_id.as_str()));
        assert_eq!(
            app.last_launched_argv.as_deref(),
            Some(&["agy".to_string(), "--resume".to_string(), "agy-2".to_string()][..])
        );
    }

    #[test]
    fn session_history_modal_renders_stably_and_handles_keyboard() {
        let mut app = app_with_data();
        app.skip_launch = true;
        app.skip_history_fetch = true;

        app.open_session_history();
        let generation = app.session_history.generation;
        app.apply_history_loaded(
            generation,
            "local".into(),
            Ok(vec![
                HistorySession {
                    agent: HistoryAgent::Claude,
                    id: "c1".into(),
                    title: "A very long historical session title that should cleanly clip and never stretch the Session history modal horizontally beyond its fixed width".into(),
                    dir: "/home/tim/Projects/very/deeply/nested/workspace/path/to/test/clipping".into(),
                    time_ms: 2000,
                },
                HistorySession {
                    agent: HistoryAgent::OpenCode,
                    id: "o2".into(),
                    title: "Second session".into(),
                    dir: "/home/tim/Projects/loom".into(),
                    time_ms: 1000,
                },
            ]),
        );

        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        let base_input = |screen_w: f32, events: Vec<egui::Event>| {
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(screen_w, 900.0),
            ));
            input.events = events;
            input
        };

        // Width stays fixed and bounded over repeated frames.
        let mut widths = Vec::new();
        for frame in 0..10 {
            let mut inp = base_input(1600.0, Vec::new());
            inp.time = Some(frame as f64 * 0.016);
            let _ = run_headless(&ctx, inp, |ui| {
                let p = app.palette();
                modals::render_modals(&mut app, ui.ctx(), &p);
            });
            if let Some(rect) = ctx.memory(|m| m.area_rect(egui::Id::unique(Some("Session history")))) {
                widths.push(rect.width());
            }
        }
        assert_eq!(widths.len(), 10);
        assert!((widths[9] - widths[2]).abs() < 1.0 && widths[9] <= 660.0, "{widths:?}");

        // ArrowDown selects the second row; Enter reopens it.
        let key_event = |key: egui::Key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run_headless(&ctx, base_input(1600.0, vec![key_event(egui::Key::ArrowDown)]), |ui| {
            let p = app.palette();
            modals::render_modals(&mut app, ui.ctx(), &p);
        });
        assert_eq!(app.session_history.selected, 1);

        let _ = run_headless(&ctx, base_input(1600.0, vec![key_event(egui::Key::Enter)]), |ui| {
            let p = app.palette();
            modals::render_modals(&mut app, ui.ctx(), &p);
        });
        assert!(!app.session_history.open);
        assert_eq!(
            app.last_launched_argv.as_deref(),
            Some(&["opencode".to_string(), "--session".to_string(), "o2".to_string()][..])
        );

        // Escape means nothing to Loom; leader then q closes the dialog.
        app.open_session_history();
        assert!(app.session_history.open);
        let _ = run_headless(&ctx, base_input(1600.0, vec![key_event(egui::Key::Escape)]), |ui| app.render(ui));
        assert!(app.session_history.open);
        let _ = run_headless(&ctx, base_input(1600.0, leader_then(egui::Key::Q)), |ui| app.render(ui));
        assert!(!app.session_history.open);
    }

    #[test]
    fn leader_close_takes_the_top_layer_first() {
        let mut app = app_with_data();
        app.open_new_workstream(Some("linear:1".into()));
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let uid = app.open_workstream_id.clone().unwrap();
        app.add_session.open = false;
        app.selected_ticket_id = Some("linear:1".into());
        app.open_add_session(&uid);
        app.dir_browser.open = true;

        app.close_top();
        assert!(!app.dir_browser.open && app.add_session.open);
        app.close_top();
        assert!(!app.add_session.open && app.open_workstream_id.is_some());
        app.close_top();
        assert!(app.open_workstream_id.is_none() && app.selected_ticket_id.is_some());
        app.close_top();
        assert!(app.selected_ticket_id.is_none());
    }

    #[test]
    fn workstream_modal_resizes_by_dragging_and_persists_size() {
        let mut app = app_with_data();
        let cfg_path = std::env::temp_dir()
            .join(format!("loom-ui-test-{}.json", uuid::Uuid::new_v4()));
        app.ui_cfg_path = Some(cfg_path.clone());

        app.open_new_workstream(None);
        app.new_workstream.title = "Resizable".into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        app.add_session.open = false;

        let ctx = egui::Context::default();
        configure_theme(&ctx, &app.palette());
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let mut t = 0.0;
        let mut frame = |app: &mut LoomApp, events: Vec<egui::Event>| {
            t += 0.05;
            let mut input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(t),
                ..Default::default()
            };
            input.events = events;
            let _ = run_headless(&ctx, input, |ui| {
                let p = app.palette();
                modals::render_modals(app, ui.ctx(), &p);
            });
        };

        // Initial render establishes the centered default 1200x820 modal.
        frame(&mut app, vec![]);
        let default_size = board::default_workstream_modal_size(screen);
        assert_eq!(default_size, egui::vec2(1200.0, 820.0));
        assert!(app.ui_settings.session_window_size.is_none());

        // Grab the right (East) edge and drag 100px outward -> width grows by 200px to 1400px.
        let right_edge = egui::pos2(screen.center().x + default_size.x * 0.5, screen.center().y);
        let dragged_right = egui::pos2(right_edge.x + 100.0, right_edge.y);
        frame(&mut app, vec![egui::Event::PointerMoved(right_edge)]);
        frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: right_edge,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        frame(&mut app, vec![egui::Event::PointerMoved(dragged_right)]);
        frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: dragged_right,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        assert!(
            app.open_workstream_id.is_some(),
            "releasing a resize drag in the scrim must not close the modal"
        );
        let [w, h] = app
            .ui_settings
            .session_window_size
            .expect("session_window_size should be set after dragging");
        assert!((w - 1400.0).abs() < 1.0, "expected width ~1400, got {w}");
        assert!((h - 820.0).abs() < 1.0, "expected height ~820, got {h}");

        // Persisted to disk on drag stop.
        let reloaded = UiSettings::load(&cfg_path);
        assert_eq!(reloaded.session_window_size, Some([w, h]));

        // Render one frame so handle rects update to the new size, then drag the SouthEast corner (+50, +40) -> 1500x900.
        frame(&mut app, vec![]);
        let se_corner = egui::pos2(screen.center().x + w * 0.5, screen.center().y + h * 0.5);
        let dragged_se = egui::pos2(se_corner.x + 50.0, se_corner.y + 40.0);
        frame(&mut app, vec![egui::Event::PointerMoved(se_corner)]);
        frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: se_corner,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        frame(&mut app, vec![egui::Event::PointerMoved(dragged_se)]);
        frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: dragged_se,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        let [w2, h2] = app
            .ui_settings
            .session_window_size
            .expect("session_window_size after SE drag");
        assert!((w2 - 1500.0).abs() < 1.0, "expected width ~1500, got {w2}");
        assert!((h2 - 900.0).abs() < 1.0, "expected height ~900, got {h2}");

        let _ = std::fs::remove_file(&cfg_path);
    }

    #[test]
    fn workstream_modal_size_clamps_to_viewport_bounds() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let huge = board::clamp_workstream_modal_size(egui::vec2(5000.0, 5000.0), screen);
        assert_eq!(huge, egui::vec2(1896.0, 1056.0));

        let tiny = board::clamp_workstream_modal_size(egui::vec2(100.0, 100.0), screen);
        assert_eq!(tiny, egui::vec2(520.0, 320.0));

        // On a very small viewport, min size doesn't exceed max size.
        let small_screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 300.0));
        let clamped = board::clamp_workstream_modal_size(egui::vec2(100.0, 100.0), small_screen);
        assert_eq!(clamped, egui::vec2(456.0, 280.0));
    }

    #[test]
    fn pulling_up_a_session_reclaims_phone_size_override() {
        let mut app = app_with_data();
        app.open_new_workstream(None);
        app.new_workstream.title = "Mobile Reclaim".into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        let wid = app.open_workstream_id.clone().expect("workstream opened");

        app.add_session.title = "shell".into();
        app.create_session_from_form();
        let sid = app.selected_session_id.clone().expect("session selected");
        poll_until(&mut app, "live terminal", |a| a.manager.terminal(&sid).is_some());

        // Give the terminal a desktop size, then close the modal and let a phone resize it.
        {
            let term = app.manager.terminal(&sid).unwrap();
            let mut backend = term.backend.lock().unwrap();
            backend.process_command(loom_term::BackendCommand::Resize(
                egui::vec2(960.0, 640.0).into(),
                egui::vec2(8.0, 16.0).into(),
            ));
            assert_eq!(backend.screen_snapshot().cols, 120);
        }
        app.close_workstream();

        app.manager.set_remote_size(&sid, 42, 48, 24).unwrap();
        assert!(app.session_terminal(&sid).unwrap().has_size_override());
        assert_eq!(app.manager.screen_snapshot(&sid).unwrap().cols, 48);

        // Pulling up the workstream/session on desktop immediately reclaims the desktop width.
        app.open_workstream(&wid, None);
        assert!(!app.session_terminal(&sid).unwrap().has_size_override());
        assert_eq!(app.manager.screen_snapshot(&sid).unwrap().cols, 120);

        // While already open, if a phone takes the size again, toggling fullscreen reclaims it too.
        app.manager.set_remote_size(&sid, 42, 48, 24).unwrap();
        assert!(app.session_terminal(&sid).unwrap().has_size_override());
        app.toggle_session_fullscreen();
        assert!(app.session_fullscreen);
        assert!(!app.session_terminal(&sid).unwrap().has_size_override());
        assert_eq!(app.manager.screen_snapshot(&sid).unwrap().cols, 120);
    }

    #[test]
    fn profiles_isolate_workstreams_tickets_and_servers() {
        let mut app = app_with_data();
        app.skip_launch = true;

        // Default profile starts with the seeded ticket "linear:1".
        assert_eq!(app.active_profile_id, DEFAULT_PROFILE_ID);
        assert_eq!(app.tickets.len(), 1);

        // Create a workstream in the default profile.
        app.open_new_workstream(None);
        app.new_workstream.title = "Personal Task".into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        assert_eq!(app.workstreams.len(), 1);
        let personal_ws_id = app.workstreams[0].id.clone();

        // Create a "Work" profile — switches to it automatically and hides Personal items.
        assert!(app.create_profile("Work"));
        let work_profile_id = app.active_profile_id.clone();
        assert_ne!(work_profile_id, DEFAULT_PROFILE_ID);
        assert!(app.workstreams.is_empty());
        assert!(app.tickets.is_empty());
        assert_eq!(
            app.profile_workstream_counts.get(DEFAULT_PROFILE_ID).copied(),
            Some(1)
        );

        // Create a workstream in "Work".
        app.open_new_workstream(None);
        app.new_workstream.title = "Work Feature".into();
        app.new_workstream.cwd = "/tmp".into();
        app.create_workstream_from_form();
        assert_eq!(app.workstreams.len(), 1);
        assert_eq!(app.workstreams[0].title, "Work Feature");
        let work_ws_id = app.workstreams[0].id.clone();

        // Switch back to Default: only Personal Task and linear:1 are visible.
        app.select_profile(DEFAULT_PROFILE_ID);
        assert_eq!(app.workstreams.len(), 1);
        assert_eq!(app.workstreams[0].id, personal_ws_id);
        assert_eq!(app.tickets.len(), 1);

        // Move Personal Task to Work via Edit Workstream form.
        app.open_edit_workstream(&personal_ws_id);
        app.edit_workstream.profile_id = work_profile_id.clone();
        app.save_edit_workstream();
        assert!(app.workstreams.is_empty());

        app.select_profile(&work_profile_id);
        assert_eq!(app.workstreams.len(), 2);
        assert!(app.workstreams.iter().any(|w| w.id == work_ws_id));
        assert!(app.workstreams.iter().any(|w| w.id == personal_ws_id));

        // Deleting Work moves its workstreams back to Default and switches to Default.
        app.delete_profile(&work_profile_id);
        assert_eq!(app.active_profile_id, DEFAULT_PROFILE_ID);
        assert_eq!(app.workstreams.len(), 2);
    }
}
