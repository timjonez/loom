//! Headless Loom server daemon (`loomd`).
//!
//! Composes [`SqliteStore`], [`SessionManager`], [`TrackerSyncService`], the
//! local Unix control socket, and the [`RemoteController`] WSS gateway without
//! any GUI dependencies.

use anyhow::{Context, Result};
use chrono::Utc;
use loom_core::control::resolve_socket_path;
use loom_core::hosts::local_host;
use loom_core::models::{Host, Session};
use loom_core::store::SqliteStore;
use loom_harness::control::{ControlApi, ControlServerHandle, serve_control_socket};
use loom_harness::manager::SessionManager;
use loom_harness::notify::{NotificationSettings, Notifier};
use loom_remote::{RemoteControlMethods, RemoteController};
use loom_tracker::{TrackerRegistry, TrackerSettings, TrackerSyncService};
use loom_tracker_huly::HulyPlugin;
use loom_tracker_linear::LinearPlugin;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::task::JoinHandle;

/// Every tracker plugin built into `loomd`.
pub fn tracker_registry() -> &'static TrackerRegistry {
    static REGISTRY: OnceLock<TrackerRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| TrackerRegistry::new().with(LinearPlugin).with(HulyPlugin))
}

pub fn default_db_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".local/share/loom/loom.db"))
        .unwrap_or_else(|| PathBuf::from("/tmp/loom.db"))
}

pub fn default_config_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config/loom"))
        .unwrap_or_else(|| PathBuf::from("/tmp/loom-config"))
}

/// Configuration for running [`LoomServer`].
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub db_path: PathBuf,
    pub config_dir: PathBuf,
    pub socket_path: PathBuf,
    /// Show desktop notifications via `notify-send` for session transitions.
    pub enable_notifications: bool,
    /// Reattach to running Rex sessions found in SQLite on startup.
    pub reattach_sessions: bool,
    /// Run background tracker sync loop using `config_dir/trackers.json`.
    pub background_tracker_sync: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            db_path: default_db_path(),
            config_dir: default_config_dir(),
            socket_path: resolve_socket_path(),
            enable_notifications: true,
            reattach_sessions: true,
            background_tracker_sync: true,
        }
    }
}

/// A running headless Loom server. Dropping it stops the control socket,
/// Remote Control gateway, and background tasks.
pub struct LoomServer {
    store: SqliteStore,
    manager: Arc<SessionManager>,
    api: ControlApi,
    remote: Arc<RemoteController>,
    control_handle: ControlServerHandle,
    bg_tasks: Vec<JoinHandle<()>>,
}

impl LoomServer {
    /// Starts `loomd` using the on-disk SQLite database at `config.db_path`.
    pub async fn start(config: ServerConfig) -> Result<Self> {
        let store = SqliteStore::open_path(&config.db_path)
            .with_context(|| format!("open sqlite store at {}", config.db_path.display()))?;
        Self::start_with_store(store, config).await
    }

    /// Starts `loomd` backed by an already-opened [`SqliteStore`] (useful for
    /// tests with in-memory databases).
    pub async fn start_with_store(store: SqliteStore, config: ServerConfig) -> Result<Self> {
        store.upsert_host(&local_host())?;
        let _ = store.expire_all_pending_questions(Utc::now().timestamp());

        let notifier = if config.enable_notifications {
            let n = Notifier::headless();
            let settings = NotificationSettings::load(config.config_dir.join("notifications.json"));
            n.set_settings(settings);
            n
        } else {
            Notifier::new(Box::new(|_| {}))
        };

        let (manager, mut event_rx) = SessionManager::headless(store.clone(), notifier);
        let manager = Arc::new(manager);

        let mut bg_tasks = Vec::new();
        bg_tasks.push(tokio::spawn(async move {
            while event_rx.recv().await.is_some() {}
        }));

        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let api = ControlApi::new(
            config.socket_path.clone(),
            manager.clone(),
            on_change.clone(),
        );
        let remote = RemoteController::new(
            api.clone(),
            tokio::runtime::Handle::current(),
            &config.config_dir,
            on_change,
        );
        api.set_extension(Some(Arc::new(RemoteControlMethods(remote.clone()))));

        let control_handle = serve_control_socket(api.clone())?;

        if config.reattach_sessions {
            reattach_running_sessions(&store, &manager, &mut bg_tasks);
        }

        if config.background_tracker_sync {
            let tracker_cfg_path = config.config_dir.join("trackers.json");
            bg_tasks.push(spawn_tracker_sync(store.clone(), tracker_cfg_path));
        }

        Ok(Self {
            store,
            manager,
            api,
            remote,
            control_handle,
            bg_tasks,
        })
    }

    pub fn store(&self) -> &SqliteStore {
        &self.store
    }

    pub fn manager(&self) -> &Arc<SessionManager> {
        &self.manager
    }

    pub fn api(&self) -> &ControlApi {
        &self.api
    }

    pub fn remote(&self) -> &Arc<RemoteController> {
        &self.remote
    }

    pub fn socket_path(&self) -> &Path {
        self.control_handle.path()
    }

    pub fn server_id(&self) -> Result<String> {
        self.store.server_id()
    }
}

impl Drop for LoomServer {
    fn drop(&mut self) {
        for task in &self.bg_tasks {
            task.abort();
        }
    }
}

fn reattach_running_sessions(
    store: &SqliteStore,
    manager: &Arc<SessionManager>,
    tasks: &mut Vec<JoinHandle<()>>,
) {
    let hosts: Vec<Host> = store.list_hosts().unwrap_or_else(|_| vec![local_host()]);
    let targets: Vec<(Session, Host)> = store
        .list_sessions(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.status.is_running())
        .map(|s| {
            let host = hosts
                .iter()
                .find(|h| h.id == s.host_id)
                .cloned()
                .unwrap_or_else(local_host);
            (s, host)
        })
        .collect();
    for (sess, host) in targets {
        let mgr = manager.clone();
        tasks.push(tokio::spawn(async move {
            mgr.reattach(&sess, &host).await;
        }));
    }
}

fn spawn_tracker_sync(store: SqliteStore, cfg_path: PathBuf) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let cfg = TrackerSettings::load(&cfg_path, tracker_registry());
            let interval = cfg.sync_interval();
            let svc =
                TrackerSyncService::from_settings(store.clone(), tracker_registry(), &cfg);
            if interval.is_some() && svc.is_configured() {
                if let Err(e) = svc.sync_all().await {
                    tracing::warn!("background tracker sync failed: {e:#}");
                }
            }
            tokio::time::sleep(interval.unwrap_or(Duration::from_secs(60))).await;
        }
    })
}
