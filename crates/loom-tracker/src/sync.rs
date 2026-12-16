use crate::huly::{HulyClient, HulyConfig};
use crate::linear::LinearClient;
use anyhow::Result;
use loom_core::models::{Ticket, TicketProvider};
use loom_core::store::SqliteStore;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackerSettings {
    pub linear_api_key: Option<String>,
    pub huly_url: Option<String>,
    pub huly_workspace: Option<String>,
    pub huly_token: Option<String>,
}

impl TrackerSettings {
    pub fn load(path: impl AsRef<Path>) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

pub struct TrackerSyncService {
    store: SqliteStore,
    linear: Option<LinearClient>,
    huly: Option<HulyClient>,
}

impl TrackerSyncService {
    pub fn from_settings(store: SqliteStore, cfg: &TrackerSettings) -> Self {
        let linear = cfg
            .linear_api_key
            .as_ref()
            .filter(|k| !k.is_empty())
            .map(|k| LinearClient::new(k.clone()));
        let huly = match (&cfg.huly_url, &cfg.huly_workspace, &cfg.huly_token) {
            (Some(u), Some(w), Some(t)) if !u.is_empty() && !w.is_empty() && !t.is_empty() => {
                Some(HulyClient::new(HulyConfig {
                    base_url: u.clone(),
                    workspace: w.clone(),
                    token: t.clone(),
                }))
            }
            _ => None,
        };
        Self {
            store,
            linear,
            huly,
        }
    }

    pub async fn sync_all(&self) -> Result<usize> {
        let mut count = 0;
        if let Some(linear) = &self.linear {
            for t in linear.fetch_active_issues().await? {
                self.store.upsert_ticket(&t)?;
                count += 1;
            }
        }
        if let Some(huly) = &self.huly {
            for t in huly.fetch_issues().await? {
                self.store.upsert_ticket(&t)?;
                count += 1;
            }
        }
        Ok(count)
    }

    pub async fn post_comment(&self, ticket: &Ticket, body: &str) -> Result<()> {
        let Some(ext_id) = ticket.external_id.as_deref() else {
            return Ok(());
        };
        match ticket.provider {
            TicketProvider::Linear => {
                if let Some(linear) = &self.linear {
                    linear.post_comment(ext_id, body).await?;
                }
            }
            TicketProvider::Huly => {
                if let Some(huly) = &self.huly {
                    huly.post_comment(ext_id, body).await?;
                }
            }
            TicketProvider::Local => {}
        }
        Ok(())
    }
}
