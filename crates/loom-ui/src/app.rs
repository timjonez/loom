use crate::theme::{Palette, configure_theme, palette};
use crate::views::{chats, graph, next, topbar, tracker};
use crate::widgets::{danger_button, pill_badge, primary_button, secondary_button};
use chrono::Utc;
use eframe::egui;
use loom_core::hosts::{discover_ssh_hosts, local_host};
use loom_core::models::{
    ChatMessage, EdgeType, HarnessKind, Host, MessageRole, NodeRole, Session, SessionEdge,
    SessionStatus, Ticket, TicketProvider, TransportKind,
};
use loom_core::store::SqliteStore;
use loom_core::worktree::create_session_worktree;
use loom_harness::adapter::HarnessEvent;
use loom_harness::manager::SessionManager;
use loom_harness::rex::RexBackend;
use loom_tracker::sync::{TrackerSettings, TrackerSyncService};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Next,
    Chats,
    Graph,
    Tracker,
}

pub struct NewSessionForm {
    pub open: bool,
    pub title: String,
    pub role: NodeRole,
    pub harness: HarnessKind,
    pub transport: TransportKind,
    pub model: String,
    pub cwd: String,
    pub parent_id: Option<String>,
    pub edge_type: EdgeType,
    pub prompt: String,
    pub auto_launch: bool,
    pub use_worktree: bool,
}

impl Default for NewSessionForm {
    fn default() -> Self {
        Self {
            open: false,
            title: String::new(),
            role: NodeRole::Thread,
            harness: HarnessKind::Claude,
            transport: TransportKind::Structured,
            model: "sonnet-4".into(),
            cwd: "/home/tim/Projects".into(),
            parent_id: None,
            edge_type: EdgeType::Tree,
            prompt: String::new(),
            auto_launch: true,
            use_worktree: false,
        }
    }
}

pub struct LoomApp {
    pub tab: Tab,
    pub store: SqliteStore,
    pub manager: Arc<SessionManager>,
    pub runtime: Arc<tokio::runtime::Runtime>,
    pub event_rx: mpsc::Receiver<(String, HarnessEvent)>,
    pub status_tx: mpsc::Sender<String>,
    pub status_rx: mpsc::Receiver<String>,
    pub hosts: Vec<Host>,
    pub rex_status: Arc<Mutex<HashMap<String, bool>>>,
    pub tickets: Vec<Ticket>,
    pub sessions: Vec<Session>,
    pub edges: Vec<SessionEdge>,
    pub active_messages: Vec<ChatMessage>,
    pub selected_ticket_id: Option<String>,
    pub selected_session_id: Option<String>,
    pub selected_host_id: String,
    pub tracker_cfg_path: PathBuf,
    pub graph_pan: egui::Vec2,
    pub graph_zoom: f32,
    pub composer_text: String,
    pub status_banner: Option<String>,
    pub new_session: NewSessionForm,
    pub show_hosts_modal: bool,
    pub show_tracker_settings: bool,
    pub linear_key_input: String,
    pub huly_url_input: String,
    pub huly_workspace_input: String,
    pub huly_token_input: String,
    pub new_ticket_key: String,
    pub new_ticket_title: String,
    pub pending_delete_session_id: Option<String>,
    pub chat_search: String,
    pub tracker_search: String,
    pub tracker_provider_filter: Option<TicketProvider>,
    theme_configured: bool,
}

impl Default for LoomApp {
    fn default() -> Self {
        let db_path = dirs_db_path();
        let store = SqliteStore::open_path(&db_path)
            .unwrap_or_else(|_| SqliteStore::open_in_memory().expect("in-memory store"));
        Self::with_store(store)
    }
}

impl LoomApp {
    pub fn with_store(store: SqliteStore) -> Self {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime"),
        );
        let (manager, event_rx) = SessionManager::new(store.clone());
        let manager = Arc::new(manager);
        let (status_tx, status_rx) = mpsc::channel(32);

        let mut hosts = vec![local_host()];
        if let Some(home) = std::env::var_os("HOME") {
            let ssh_cfg = PathBuf::from(&home).join(".ssh/config");
            hosts.extend(discover_ssh_hosts(ssh_cfg));
        }
        for h in &hosts {
            let _ = store.upsert_host(h);
        }

        if store.list_tickets().map(|t| t.is_empty()).unwrap_or(true) {
            seed_initial_workspace(&store);
        }

        let cfg_path = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".config/loom/trackers.json"))
            .unwrap_or_else(|| PathBuf::from("/tmp/loom-trackers.json"));
        let tracker_cfg = TrackerSettings::load(&cfg_path);

        let mut app = Self {
            tab: Tab::Graph,
            store,
            manager,
            runtime,
            event_rx,
            status_tx,
            status_rx,
            hosts,
            rex_status: Arc::new(Mutex::new(HashMap::new())),
            tickets: Vec::new(),
            sessions: Vec::new(),
            edges: Vec::new(),
            active_messages: Vec::new(),
            selected_ticket_id: None,
            selected_session_id: None,
            selected_host_id: "local".into(),
            tracker_cfg_path: cfg_path,
            graph_pan: egui::Vec2::new(40.0, 32.0),
            graph_zoom: 1.0,
            composer_text: String::new(),
            status_banner: None,
            new_session: NewSessionForm::default(),
            show_hosts_modal: false,
            show_tracker_settings: false,
            linear_key_input: tracker_cfg.linear_api_key.unwrap_or_default(),
            huly_url_input: tracker_cfg.huly_url.unwrap_or_default(),
            huly_workspace_input: tracker_cfg.huly_workspace.unwrap_or_default(),
            huly_token_input: tracker_cfg.huly_token.unwrap_or_default(),
            new_ticket_key: String::new(),
            new_ticket_title: String::new(),
            pending_delete_session_id: None,
            chat_search: String::new(),
            tracker_search: String::new(),
            tracker_provider_filter: None,
            theme_configured: false,
        };
        app.reload();
        if app.selected_ticket_id.is_none() {
            app.selected_ticket_id = app.tickets.first().map(|t| t.id.clone());
            app.reload();
        }
        app
    }

    pub fn poll_events(&mut self) {
        let mut dirty = false;
        while let Ok((sid, ev)) = self.event_rx.try_recv() {
            self.manager.apply_event(&sid, &ev);
            dirty = true;
        }
        while let Ok(msg) = self.status_rx.try_recv() {
            self.status_banner = Some(msg);
            dirty = true;
        }
        if dirty {
            self.reload();
        }
    }

    pub fn reload(&mut self) {
        self.hosts = self.store.list_hosts().unwrap_or_default();
        self.tickets = self.store.list_tickets().unwrap_or_default();
        self.sessions = self
            .store
            .list_sessions(self.selected_ticket_id.as_deref())
            .unwrap_or_default();
        if let Some(tid) = &self.selected_ticket_id {
            self.edges = self.store.list_edges_for_ticket(tid).unwrap_or_default();
        } else {
            self.edges.clear();
        }
        if let Some(sid) = &self.selected_session_id {
            self.active_messages = self.store.list_messages(sid).unwrap_or_default();
        }
    }

    pub fn select_session(&mut self, sid: &str) {
        self.selected_session_id = Some(sid.to_string());
        self.active_messages = self.store.list_messages(sid).unwrap_or_default();
    }

    pub fn launch_selected_session(&mut self) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        let Some(sess) = self.sessions.iter().find(|s| s.id == sid).cloned() else {
            return;
        };
        self.launch_session_obj(sess, None);
    }

    pub fn launch_session_obj(&mut self, sess: Session, prompt: Option<String>) {
        let host = self
            .hosts
            .iter()
            .find(|h| h.id == sess.host_id)
            .cloned()
            .unwrap_or_else(local_host);
        let mgr = self.manager.clone();
        let tx = mgr.event_sender();
        let sid = sess.id.clone();
        self.runtime.spawn(async move {
            if let Err(err) = mgr.launch_session(&sess, &host, prompt).await {
                let _ = tx
                    .send((
                        sid.clone(),
                        HarnessEvent::Message {
                            role: MessageRole::System,
                            text: format!("Launch failed: {err:#}"),
                            raw_json: "{}".into(),
                        },
                    ))
                    .await;
                let _ = tx
                    .send((sid, HarnessEvent::StatusChanged(SessionStatus::Failed)))
                    .await;
            }
        });
        self.reload();
    }

    pub fn stop_selected_session(&mut self) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        let mgr = self.manager.clone();
        self.runtime.spawn(async move {
            mgr.stop_session(&sid).await;
        });
        self.reload();
    }

    pub fn send_composer_message(&mut self) {
        let msg = self.composer_text.trim().to_string();
        if msg.is_empty() {
            return;
        }
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        self.composer_text.clear();
        let is_pty = self
            .sessions
            .iter()
            .find(|s| s.id == sid)
            .map(|s| s.transport == TransportKind::RexPty)
            .unwrap_or(false);
        let mgr = self.manager.clone();
        self.runtime.spawn(async move {
            if is_pty {
                let mut bytes = msg.into_bytes();
                bytes.push(b'\n');
                let _ = mgr.send_pty_bytes(&sid, bytes).await;
            } else {
                let _ = mgr.send_message(&sid, msg).await;
            }
        });
        self.reload();
    }

    pub fn respond_permission(&mut self, request_id: String, allow: bool) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        let mgr = self.manager.clone();
        self.runtime.spawn(async move {
            let _ = mgr.respond_permission(&sid, request_id, allow, false).await;
        });
        self.reload();
    }

    pub fn create_session_from_form(&mut self) {
        let Some(ticket_id) = self.selected_ticket_id.clone() else {
            self.status_banner = Some("Select or create a ticket first.".into());
            return;
        };
        let title = if self.new_session.title.trim().is_empty() {
            format!("{} session", self.new_session.harness.as_str())
        } else {
            self.new_session.title.trim().to_string()
        };
        let now = Utc::now().timestamp();
        let sid = format!("s-{}", uuid::Uuid::new_v4());
        let has_parent = self.new_session.parent_id.is_some();
        let status = if has_parent && self.new_session.edge_type == EdgeType::Dependency {
            SessionStatus::WaitingOnSibling
        } else {
            SessionStatus::Ready
        };

        let host = self
            .hosts
            .iter()
            .find(|h| h.id == self.selected_host_id)
            .cloned()
            .unwrap_or_else(local_host);
        let cwd = self.new_session.cwd.trim().to_string();
        let worktree_path = if self.new_session.use_worktree {
            match create_session_worktree(&host, &cwd, &sid) {
                Ok(wt) => Some(wt),
                Err(err) => {
                    self.status_banner = Some(format!("Worktree skipped: {err}"));
                    None
                }
            }
        } else {
            None
        };

        let sess = Session {
            id: sid.clone(),
            ticket_id,
            host_id: self.selected_host_id.clone(),
            node_role: self.new_session.role,
            title,
            harness: self.new_session.harness,
            transport: self.new_session.transport,
            model: self.new_session.model.trim().to_string(),
            mode: "auto".into(),
            status,
            harness_session_id: None,
            rex_block_id: None,
            cwd,
            worktree_path,
            created_at: now,
            updated_at: now,
        };
        let _ = self.store.upsert_session(&sess);
        if let Some(pid) = &self.new_session.parent_id {
            let _ = self.store.add_edge(&SessionEdge {
                parent_id: pid.clone(),
                child_id: sid.clone(),
                edge_type: self.new_session.edge_type,
            });
        }
        let prompt = (!self.new_session.prompt.trim().is_empty())
            .then(|| self.new_session.prompt.trim().to_string());
        let auto_launch = self.new_session.auto_launch && status == SessionStatus::Ready;
        self.new_session.open = false;
        self.new_session.title.clear();
        self.new_session.prompt.clear();
        self.select_session(&sid);
        self.reload();

        if auto_launch {
            self.launch_session_obj(sess, prompt);
            self.tab = Tab::Chats;
        }
    }

    pub fn create_local_ticket(&mut self) {
        let title = self.new_ticket_title.trim().to_string();
        if title.is_empty() {
            return;
        }
        let key = if self.new_ticket_key.trim().is_empty() {
            format!("LOCAL-{}", self.tickets.len() + 1)
        } else {
            self.new_ticket_key.trim().to_string()
        };
        let id = format!("local-{}", uuid::Uuid::new_v4());
        let t = Ticket {
            id: id.clone(),
            provider: TicketProvider::Local,
            external_id: None,
            external_key: key,
            title,
            description: String::new(),
            status: "Todo".into(),
            url: None,
            default_host_id: Some(self.selected_host_id.clone()),
            workspace_path: Some("/home/tim/Projects".into()),
            updated_at: Utc::now().timestamp(),
        };
        let _ = self.store.upsert_ticket(&t);
        self.new_ticket_key.clear();
        self.new_ticket_title.clear();
        self.selected_ticket_id = Some(id);
        self.reload();
    }

    pub fn save_tracker_settings(&mut self) {
        let cfg = TrackerSettings {
            linear_api_key: (!self.linear_key_input.trim().is_empty())
                .then(|| self.linear_key_input.trim().to_string()),
            huly_url: (!self.huly_url_input.trim().is_empty())
                .then(|| self.huly_url_input.trim().to_string()),
            huly_workspace: (!self.huly_workspace_input.trim().is_empty())
                .then(|| self.huly_workspace_input.trim().to_string()),
            huly_token: (!self.huly_token_input.trim().is_empty())
                .then(|| self.huly_token_input.trim().to_string()),
        };
        match cfg.save(&self.tracker_cfg_path) {
            Ok(()) => {
                self.status_banner = Some("Saved tracker settings.".into());
                self.show_tracker_settings = false;
            }
            Err(e) => {
                self.status_banner = Some(format!("Failed to save settings: {e}"));
            }
        }
    }

    pub fn send_pty_raw(&mut self, bytes: Vec<u8>) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        let mgr = self.manager.clone();
        self.runtime.spawn(async move {
            let _ = mgr.send_pty_bytes(&sid, bytes).await;
        });
    }

    pub fn delete_session(&mut self, sid: &str) {
        let _ = self.store.delete_session(sid);
        if self.selected_session_id.as_deref() == Some(sid) {
            self.selected_session_id = None;
        }
        self.reload();
    }

    pub fn post_summary_to_tracker(&mut self, sid: &str) {
        let Some(sess) = self.sessions.iter().find(|s| s.id == sid).cloned() else {
            return;
        };
        let Some(ticket) = self.tickets.iter().find(|t| t.id == sess.ticket_id).cloned() else {
            return;
        };
        let msgs = self.store.list_messages(sid).unwrap_or_default();
        let last_agent = msgs
            .iter()
            .rev()
            .find(|m| m.role == MessageRole::Assistant)
            .and_then(|m| {
                serde_json::from_str::<serde_json::Value>(&m.content_json)
                    .ok()
                    .and_then(|v| v.get("text").and_then(|t| t.as_str()).map(str::to_string))
            })
            .unwrap_or_else(|| format!("Session '{}' finished on {}.", sess.title, sess.harness.as_str()));
        let body = format!("**Loom Session ({} · {})**\n\n{}", sess.title, sess.harness.as_str(), last_agent);
        let store = self.store.clone();
        let cfg = TrackerSettings::load(&self.tracker_cfg_path);
        let tx = self.status_tx.clone();
        self.runtime.spawn(async move {
            let svc = TrackerSyncService::from_settings(store, &cfg);
            let msg = match svc.post_comment(&ticket, &body).await {
                Ok(()) => format!("Posted summary to {}.", ticket.external_key),
                Err(e) => format!("Failed to post comment: {e}"),
            };
            let _ = tx.send(msg).await;
        });
    }

    pub fn trigger_tracker_sync(&mut self) {
        let store = self.store.clone();
        let cfg = TrackerSettings::load(&self.tracker_cfg_path);
        let tx = self.status_tx.clone();
        self.status_banner = Some("Syncing Linear & Huly...".into());
        self.runtime.spawn(async move {
            let svc = TrackerSyncService::from_settings(store, &cfg);
            let msg = match svc.sync_all().await {
                Ok(n) => format!("Synced {n} tickets from Linear & Huly."),
                Err(e) => format!("Tracker sync failed: {e}"),
            };
            let _ = tx.send(msg).await;
        });
    }

    pub fn check_rex_hosts(&mut self) {
        let hosts = self.hosts.clone();
        let map = self.rex_status.clone();
        self.runtime.spawn(async move {
            for h in hosts {
                let ok = RexBackend::check_available(&h).await;
                map.lock().expect("rex map").insert(h.id, ok);
            }
        });
    }

    pub fn install_rex_on_host(&mut self, host: Host) {
        let map = self.rex_status.clone();
        self.status_banner = Some(format!("Installing rex server on {}...", host.name));
        self.runtime.spawn(async move {
            if RexBackend::install_remote_server(&host).await.is_ok() {
                map.lock().expect("rex map").insert(host.id, true);
            }
        });
    }
}

impl eframe::App for LoomApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.theme_configured {
            configure_theme(ctx);
            self.theme_configured = true;
        }
        self.poll_events();

        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::N)) {
            self.new_session.open = true;
        }

        let p = palette();
        egui::TopBottomPanel::top("loom_topbar")
            .exact_height(52.0)
            .frame(
                egui::Frame::NONE
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                    .inner_margin(egui::Margin::symmetric(16, 8)),
            )
            .show(ctx, |ui| {
                topbar::render_topbar(self, ui, &p);
            });

        if let Some(banner) = self.status_banner.clone() {
            egui::TopBottomPanel::bottom("loom_status_bar")
                .exact_height(32.0)
                .frame(
                    egui::Frame::NONE
                        .fill(p.surface)
                        .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                        .inner_margin(egui::Margin::symmetric(16, 6)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot_rect.center(), 3.5, p.accent);
                        ui.label(
                            egui::RichText::new(banner)
                                .size(12.0)
                                .color(p.text_secondary),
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
            .show(ctx, |ui| match self.tab {
                Tab::Next => next::render_next(self, ui, &p),
                Tab::Chats => chats::render_chats(self, ui, &p),
                Tab::Graph => graph::render_graph(self, ui, &p),
                Tab::Tracker => tracker::render_tracker(self, ui, &p),
            });

        render_new_session_modal(self, ctx, &p);
        render_hosts_modal(self, ctx, &p);
        render_delete_confirm_modal(self, ctx, &p);

        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}

fn render_new_session_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.new_session.open {
        return;
    }
    let mut open = app.new_session.open;
    egui::Window::new("New Agent Session")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(460.0)
        .show(ctx, |ui| {
            egui::Grid::new("new_sess_grid")
                .num_columns(2)
                .spacing([14.0, 10.0])
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("Title").color(p.text_secondary));
                    ui.add(
                        egui::TextEdit::singleline(&mut app.new_session.title)
                            .hint_text("e.g. Implement auth middleware")
                            .desired_width(300.0),
                    );
                    ui.end_row();

                    ui.label(egui::RichText::new("Harness").color(p.text_secondary));
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut app.new_session.harness, HarnessKind::Claude, "claude");
                        ui.selectable_value(&mut app.new_session.harness, HarnessKind::OpenCode, "opencode");
                        ui.selectable_value(&mut app.new_session.harness, HarnessKind::Agy, "agy");
                    });
                    ui.end_row();

                    ui.label(egui::RichText::new("Transport").color(p.text_secondary));
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut app.new_session.transport, TransportKind::Structured, "Structured Chat");
                        ui.selectable_value(&mut app.new_session.transport, TransportKind::RexPty, "Rex PTY (SSH-safe)");
                    });
                    ui.end_row();

                    ui.label(egui::RichText::new("Role").color(p.text_secondary));
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut app.new_session.role, NodeRole::Head, "HEAD");
                        ui.selectable_value(&mut app.new_session.role, NodeRole::Thread, "THREAD");
                        ui.selectable_value(&mut app.new_session.role, NodeRole::Waiting, "WAITING");
                    });
                    ui.end_row();

                    ui.label(egui::RichText::new("Model").color(p.text_secondary));
                    ui.add(egui::TextEdit::singleline(&mut app.new_session.model).desired_width(300.0));
                    ui.end_row();

                    ui.label(egui::RichText::new("Directory (cwd)").color(p.text_secondary));
                    ui.add(egui::TextEdit::singleline(&mut app.new_session.cwd).desired_width(300.0));
                    ui.end_row();

                    ui.label(egui::RichText::new("Parent / Blocker").color(p.text_secondary));
                    let parent_lbl = app
                        .new_session
                        .parent_id
                        .as_ref()
                        .and_then(|pid| app.sessions.iter().find(|s| &s.id == pid))
                        .map(|s| s.title.clone())
                        .unwrap_or_else(|| "None (root)".into());
                    egui::ComboBox::from_id_salt("new_sess_parent")
                        .selected_text(parent_lbl)
                        .width(300.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut app.new_session.parent_id, None, "None (root)");
                            for s in &app.sessions {
                                ui.selectable_value(&mut app.new_session.parent_id, Some(s.id.clone()), &s.title);
                            }
                        });
                    ui.end_row();

                    if app.new_session.parent_id.is_some() {
                        ui.label(egui::RichText::new("Edge Type").color(p.text_secondary));
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut app.new_session.edge_type, EdgeType::Tree, "Tree");
                            ui.selectable_value(&mut app.new_session.edge_type, EdgeType::Dependency, "Blocks (Dependency)");
                        });
                        ui.end_row();
                    }

                    ui.label(egui::RichText::new("Initial Prompt").color(p.text_secondary));
                    ui.add(
                        egui::TextEdit::multiline(&mut app.new_session.prompt)
                            .hint_text("Optional instructions for the agent…")
                            .desired_rows(3)
                            .desired_width(300.0),
                    );
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.checkbox(&mut app.new_session.use_worktree, "Isolate in git worktree");
            ui.checkbox(&mut app.new_session.auto_launch, "Launch immediately if Ready");
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, "Create Session", p).clicked() {
                        app.create_session_from_form();
                    }
                    if secondary_button(ui, "Cancel", p).clicked() {
                        app.new_session.open = false;
                    }
                });
            });
        });
    if !open {
        app.new_session.open = false;
    }
}

fn render_hosts_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.show_hosts_modal {
        return;
    }
    let mut open = app.show_hosts_modal;
    let hosts = app.hosts.clone();
    let rex_map = app.rex_status.lock().expect("rex map").clone();
    let mut install_target: Option<Host> = None;
    let mut refresh = false;

    egui::Window::new("Hosts & Rex Servers")
        .open(&mut open)
        .collapsible(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(500.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Discovered from ~/.ssh/config")
                        .size(12.0)
                        .color(p.text_muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if secondary_button(ui, "Check Rex Availability", p).clicked() {
                        refresh = true;
                    }
                });
            });
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            for h in hosts {
                egui::Frame::NONE
                    .fill(p.card)
                    .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let uri = h.ssh_uri.as_deref().unwrap_or("local");
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(&h.name).strong().color(p.text));
                                ui.label(egui::RichText::new(uri).size(11.5).color(p.text_muted));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if h.ssh_uri.is_some()
                                    && secondary_button(ui, "Install Rex", p).clicked()
                                {
                                    install_target = Some(h.clone());
                                }
                                match rex_map.get(&h.id) {
                                    Some(true) => {
                                        pill_badge(ui, "rex ready", p.finished, p.finished_soft)
                                    }
                                    Some(false) => {
                                        pill_badge(ui, "rex missing", p.needs_you, p.needs_you_soft)
                                    }
                                    None => pill_badge(
                                        ui,
                                        "unchecked",
                                        p.text_muted,
                                        p.elevated,
                                    ),
                                }
                            });
                        });
                    });
                ui.add_space(6.0);
            }
        });
    app.show_hosts_modal = open;
    if refresh {
        app.check_rex_hosts();
    }
    if let Some(h) = install_target {
        app.install_rex_on_host(h);
    }
}

fn render_delete_confirm_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    let Some(sid) = app.pending_delete_session_id.clone() else {
        return;
    };
    let title = app
        .sessions
        .iter()
        .find(|s| s.id == sid)
        .map(|s| s.title.clone())
        .unwrap_or_else(|| "this session".into());

    let mut open = true;
    egui::Window::new("Delete Session?")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(360.0)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(format!(
                    "Are you sure you want to delete \"{title}\"? This removes the node and its edges from the graph."
                ))
                .size(13.0)
                .color(p.text_secondary),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if danger_button(ui, "Delete Session", p).clicked() {
                        app.delete_session(&sid);
                        app.pending_delete_session_id = None;
                    }
                    if secondary_button(ui, "Cancel", p).clicked() {
                        app.pending_delete_session_id = None;
                    }
                });
            });
        });
    if !open {
        app.pending_delete_session_id = None;
    }
}

fn dirs_db_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".local/share/loom/loom.db"))
        .unwrap_or_else(|| PathBuf::from("/tmp/loom.db"))
}

fn seed_initial_workspace(store: &SqliteStore) {
    let now = Utc::now().timestamp();
    let t_linear = Ticket {
        id: "ticket-eng-42".into(),
        provider: TicketProvider::Linear,
        external_id: Some("lin-42".into()),
        external_key: "ENG-42".into(),
        title: "Hot reloading, hot swapping, and breakpoints for CLI".into(),
        description: "Sample Linear ticket with multi-session DAG".into(),
        status: "In Progress".into(),
        url: None,
        default_host_id: Some("local".into()),
        workspace_path: Some("/home/tim/Projects".into()),
        updated_at: now,
    };
    let t_huly = Ticket {
        id: "ticket-huly-7".into(),
        provider: TicketProvider::Huly,
        external_id: Some("huly-7".into()),
        external_key: "HULY-7".into(),
        title: "Rex SSH session persistence & OSC 7501".into(),
        description: "Self-hosted Huly ticket".into(),
        status: "Todo".into(),
        url: None,
        default_host_id: Some("local".into()),
        workspace_path: Some("/home/tim/Projects".into()),
        updated_at: now - 10,
    };
    let _ = store.upsert_ticket(&t_linear);
    let _ = store.upsert_ticket(&t_huly);

    let mk = |id: &str,
              role: NodeRole,
              title: &str,
              harness: HarnessKind,
              transport: TransportKind,
              model: &str,
              mode: &str,
              status: SessionStatus| Session {
        id: id.into(),
        ticket_id: t_linear.id.clone(),
        host_id: "local".into(),
        node_role: role,
        title: title.into(),
        harness,
        transport,
        model: model.into(),
        mode: mode.into(),
        status,
        harness_session_id: None,
        rex_block_id: None,
        cwd: "/home/tim/Projects".into(),
        worktree_path: None,
        created_at: now,
        updated_at: now,
    };

    let nodes = [
        mk("s-head", NodeRole::Head, "Hot reloading & breakpoints architecture", HarnessKind::Agy, TransportKind::Structured, "gemini-4-neon", "discuss", SessionStatus::Working),
        mk("s-t1", NodeRole::Thread, "Live hot-swapping semantics", HarnessKind::Agy, TransportKind::Structured, "gemini-4-neon", "discuss", SessionStatus::Working),
        mk("s-t2", NodeRole::Thread, "CLI hot-reload loop & UX", HarnessKind::Claude, TransportKind::Structured, "sonnet-4", "plan", SessionStatus::Working),
        mk("s-r1", NodeRole::Thread, "Mid-function resume after enclosing edit", HarnessKind::Agy, TransportKind::Structured, "gemini-4-neon", "discuss", SessionStatus::Ready),
        mk("s-w1", NodeRole::Waiting, "Commit-driven auto-resume vs manual", HarnessKind::OpenCode, TransportKind::RexPty, "gpt-5", "auto", SessionStatus::WaitingOnSibling),
        mk("s-w2", NodeRole::Waiting, "Primary CLI live-dev frontend & protocol", HarnessKind::OpenCode, TransportKind::RexPty, "gpt-5", "auto", SessionStatus::WaitingOnSibling),
        mk("s-n1", NodeRole::Thread, "Hot-swapping healthy functions by Id", HarnessKind::Claude, TransportKind::Structured, "opus-4", "auto", SessionStatus::NeedsYou),
        mk("s-n2", NodeRole::Thread, "Pinned CLI command vs runs-style sequence", HarnessKind::Agy, TransportKind::Structured, "gemini-4-neon", "discuss", SessionStatus::NeedsYou),
    ];
    for n in &nodes {
        let _ = store.upsert_session(n);
    }

    let edges = [
        ("s-head", "s-t1", EdgeType::Tree),
        ("s-head", "s-t2", EdgeType::Tree),
        ("s-t1", "s-r1", EdgeType::Tree),
        ("s-t1", "s-w1", EdgeType::Tree),
        ("s-t2", "s-w2", EdgeType::Tree),
        ("s-w1", "s-n1", EdgeType::Dependency),
        ("s-w2", "s-n2", EdgeType::Dependency),
    ];
    for (p, c, et) in edges {
        let _ = store.add_edge(&SessionEdge {
            parent_id: p.into(),
            child_id: c.into(),
            edge_type: et,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_all_tabs_headlessly_in_egui() {
        let store = SqliteStore::open_in_memory().unwrap();
        let mut app = LoomApp::with_store(store);
        let ctx = egui::Context::default();
        configure_theme(&ctx);

        for tab in [Tab::Graph, Tab::Next, Tab::Chats, Tab::Tracker] {
            app.tab = tab;
            let raw = egui::RawInput::default();
            let _ = ctx.run(raw, |ctx| {
                let p = palette();
                egui::TopBottomPanel::top("t").show(ctx, |ui| topbar::render_topbar(&mut app, ui, &p));
                egui::CentralPanel::default().show(ctx, |ui| match app.tab {
                    Tab::Next => next::render_next(&mut app, ui, &p),
                    Tab::Chats => chats::render_chats(&mut app, ui, &p),
                    Tab::Graph => graph::render_graph(&mut app, ui, &p),
                    Tab::Tracker => tracker::render_tracker(&mut app, ui, &p),
                });
            });
        }
        assert_eq!(app.sessions.len(), 8);
    }
}
