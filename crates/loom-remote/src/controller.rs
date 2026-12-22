use crate::auth::{Pairing, pairing_uri};
use crate::net::{CandidateAddress, advertised_host, candidate_addresses, resolve_bind};
use crate::server::{ConnectionInfo, RemoteServer};
use crate::settings::RemoteSettings;
use crate::tls::TlsIdentity;
use anyhow::{Context, Result, bail};
use loom_core::models::RemoteDevice;
use loom_harness::control::{ControlApi, ControlExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What Settings and `loom remote status` show.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteStatus {
    pub enabled: bool,
    pub listening: bool,
    /// `host:port` phones connect to.
    pub address: Option<String>,
    pub fingerprint: Option<String>,
    pub error: Option<String>,
    pub connections: Vec<ConnectionInfo>,
    pub candidates: Vec<CandidateAddress>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInfo {
    pub code: String,
    /// Unix seconds.
    pub expires_at: i64,
    /// The `loom://pair` link to show as a QR code.
    pub uri: String,
}

struct Running {
    server: RemoteServer,
    host: IpAddr,
    port: u16,
    fingerprint: String,
}

struct State {
    settings: RemoteSettings,
    running: Option<Running>,
    error: Option<String>,
    /// Network addresses, re-listed at most every [`CANDIDATES_TTL`]; the
    /// desktop window asks for the status every frame.
    candidates: Option<(Instant, Vec<CandidateAddress>)>,
}

const CANDIDATES_TTL: Duration = Duration::from_secs(5);

/// Owns Remote Control for the desktop app: its settings, the gateway, the
/// pairing code and the paired devices.
pub struct RemoteController {
    api: ControlApi,
    runtime: tokio::runtime::Handle,
    settings_path: PathBuf,
    identity_dir: PathBuf,
    pairing: Arc<Pairing>,
    server_name: String,
    on_change: Arc<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
}

fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Loom".into())
}

fn host_for_uri(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    }
}

impl RemoteController {
    /// Settings live in `config_dir/remote.json` and the certificate in
    /// `config_dir/remote/`. Starts the gateway when it's enabled.
    pub fn new(
        api: ControlApi,
        runtime: tokio::runtime::Handle,
        config_dir: &Path,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let settings_path = config_dir.join("remote.json");
        let settings = RemoteSettings::load(&settings_path);
        let ctl = Arc::new(Self {
            api,
            runtime,
            settings_path,
            identity_dir: config_dir.join("remote"),
            pairing: Arc::new(Pairing::new()),
            server_name: host_name(),
            on_change,
            state: Mutex::new(State {
                settings,
                running: None,
                error: None,
                candidates: None,
            }),
        });
        ctl.restart();
        ctl
    }

    pub fn settings(&self) -> RemoteSettings {
        self.state.lock().expect("remote state").settings.clone()
    }

    /// Saves `settings` and restarts the gateway to match.
    pub fn update_settings(&self, settings: RemoteSettings) -> Result<()> {
        settings.save(&self.settings_path)?;
        self.state.lock().expect("remote state").settings = settings;
        self.restart();
        Ok(())
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<()> {
        let mut s = self.settings();
        s.enabled = enabled;
        self.update_settings(s)
    }

    /// Stops the gateway and starts it again from the current settings.
    pub fn restart(&self) {
        let mut st = self.state.lock().expect("remote state");
        st.running = None;
        st.error = None;
        self.pairing.cancel();
        if st.settings.enabled {
            match self.start(&st.settings) {
                Ok(running) => {
                    tracing::info!(
                        "Remote Control listening on {}",
                        running.server.local_addr()
                    );
                    st.running = Some(running);
                }
                Err(e) => {
                    tracing::warn!("Remote Control couldn't start: {e:#}");
                    st.error = Some(format!("{e:#}"));
                }
            }
        }
        drop(st);
        (self.on_change)();
    }

    fn start(&self, settings: &RemoteSettings) -> Result<Running> {
        let candidates = candidate_addresses();
        let bind = resolve_bind(settings.bind_address.as_deref(), &candidates)?;
        let identity = TlsIdentity::load_or_create(&self.identity_dir)?;
        let on_change = self.on_change.clone();
        let server = RemoteServer::start(
            &self.runtime,
            self.api.clone(),
            SocketAddr::new(bind, settings.port),
            &identity,
            self.pairing.clone(),
            self.server_name.clone(),
            Arc::new(move || on_change()),
        )?;
        Ok(Running {
            port: server.local_addr().port(),
            server,
            host: advertised_host(bind, &candidates),
            fingerprint: identity.fingerprint,
        })
    }

    pub fn status(&self) -> RemoteStatus {
        let mut st = self.state.lock().expect("remote state");
        let candidates = match &st.candidates {
            Some((at, list)) if at.elapsed() < CANDIDATES_TTL => list.clone(),
            _ => {
                let list = candidate_addresses();
                st.candidates = Some((Instant::now(), list.clone()));
                list
            }
        };
        let running = st.running.as_ref();
        RemoteStatus {
            enabled: st.settings.enabled,
            listening: running.is_some(),
            address: running.map(|r| format!("{}:{}", host_for_uri(r.host), r.port)),
            fingerprint: running.map(|r| r.fingerprint.clone()),
            error: st.error.clone(),
            connections: running.map(|r| r.server.connections()).unwrap_or_default(),
            candidates,
        }
    }

    pub fn connection_count(&self) -> usize {
        let st = self.state.lock().expect("remote state");
        st.running.as_ref().map_or(0, |r| r.server.connections().len())
    }

    fn pairing_info(&self, code: String, expires_at: i64) -> Option<PairingInfo> {
        let st = self.state.lock().expect("remote state");
        let r = st.running.as_ref()?;
        Some(PairingInfo {
            uri: pairing_uri(&host_for_uri(r.host), r.port, &r.fingerprint, &code, &self.server_name),
            code,
            expires_at,
        })
    }

    /// A new one-time pairing code, replacing any earlier one.
    pub fn begin_pairing(&self) -> Result<PairingInfo> {
        if self.state.lock().expect("remote state").running.is_none() {
            bail!("Remote Control isn't running; turn it on in Settings first");
        }
        let offer = self.pairing.offer();
        let info = self
            .pairing_info(offer.code, offer.expires_at)
            .context("Remote Control stopped")?;
        (self.on_change)();
        Ok(info)
    }

    /// The pairing code still waiting to be used, if any.
    pub fn current_pairing(&self) -> Option<PairingInfo> {
        let offer = self.pairing.current()?;
        self.pairing_info(offer.code, offer.expires_at)
    }

    pub fn cancel_pairing(&self) {
        self.pairing.cancel();
    }

    pub fn devices(&self) -> Result<Vec<RemoteDevice>> {
        self.api.manager().store().list_remote_devices()
    }

    /// Forgets the device and closes its connections.
    pub fn revoke(&self, device_id: &str) -> Result<()> {
        if !self.api.manager().store().delete_remote_device(device_id)? {
            bail!("device not found: {device_id}");
        }
        if let Some(r) = &self.state.lock().expect("remote state").running {
            r.server.disconnect_device(device_id);
        }
        (self.on_change)();
        Ok(())
    }
}

#[derive(Deserialize)]
struct DeviceParams {
    device_id: String,
}

#[derive(Deserialize)]
struct EnableParams {
    enabled: bool,
}

/// Serves `remote.*` on the local control socket, for `loom remote`.
pub struct RemoteControlMethods(pub Arc<RemoteController>);

#[async_trait::async_trait]
impl ControlExtension for RemoteControlMethods {
    async fn call(&self, method: &str, params: Value) -> Option<Result<Value>> {
        let ctl = &self.0;
        let params = if params.is_null() { json!({}) } else { params };
        let res = match method {
            "remote.status" => Ok(serde_json::to_value(ctl.status()).unwrap_or_default()),
            "remote.pair" => ctl
                .begin_pairing()
                .map(|p| serde_json::to_value(p).unwrap_or_default()),
            "remote.devices" => ctl
                .devices()
                .map(|d| serde_json::to_value(d).unwrap_or_default()),
            "remote.revoke" => serde_json::from_value::<DeviceParams>(params)
                .context("invalid method params")
                .and_then(|p| ctl.revoke(&p.device_id))
                .map(|_| json!({"revoked": true})),
            "remote.enable" => serde_json::from_value::<EnableParams>(params)
                .context("invalid method params")
                .and_then(|p| ctl.set_enabled(p.enabled))
                .map(|_| serde_json::to_value(ctl.status()).unwrap_or_default()),
            _ => return None,
        };
        Some(res)
    }
}
