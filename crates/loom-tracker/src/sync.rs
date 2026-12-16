use crate::huly::{HulyClient, HulyConfig};
use crate::linear::LinearClient;
use anyhow::Result;
use loom_core::models::{Ticket, TicketProvider};
use loom_core::store::SqliteStore;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct TicketComment {
    pub author: String,
    pub body: String,
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct TicketDetails {
    pub ticket_id: String,
    pub description: String,
    pub priority: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    pub due_date: Option<i64>,
    pub comments: Vec<TicketComment>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackerSettings {
    pub linear_api_key: Option<String>,
    pub huly_url: Option<String>,
    pub huly_workspace: Option<String>,
    pub huly_token: Option<String>,
    /// Background sync interval. Defaults to 10 minutes; 0 disables it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_interval_minutes: Option<u64>,
}

impl TrackerSettings {
    pub fn sync_interval(&self) -> Option<std::time::Duration> {
        match self.sync_interval_minutes.unwrap_or(10) {
            0 => None,
            m => Some(std::time::Duration::from_secs(m * 60)),
        }
    }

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

    pub fn is_configured(&self) -> bool {
        self.linear.is_some() || self.huly.is_some()
    }

    /// Fetches from every configured tracker, then writes all tickets in one
    /// transaction so the store lock is never held across network I/O.
    pub async fn sync_all(&self) -> Result<usize> {
        let mut tickets = Vec::new();
        if let Some(linear) = &self.linear {
            tickets.extend(linear.fetch_active_issues().await?);
        }
        if let Some(huly) = &self.huly {
            tickets.extend(huly.fetch_issues().await?);
        }
        self.store.upsert_tickets(&tickets)?;
        Ok(tickets.len())
    }

    pub async fn fetch_ticket_details(&self, ticket: &Ticket) -> Result<TicketDetails> {
        let details = match ticket.provider {
            TicketProvider::Huly => {
                if let Some(huly) = &self.huly {
                    huly.fetch_issue_details(ticket).await?
                } else {
                    TicketDetails {
                        ticket_id: ticket.id.clone(),
                        description: ticket.description.clone(),
                        ..Default::default()
                    }
                }
            }
            TicketProvider::Linear => TicketDetails {
                ticket_id: ticket.id.clone(),
                description: ticket.description.clone(),
                ..Default::default()
            },
        };
        if !details.description.is_empty() && details.description != ticket.description {
            let mut updated = ticket.clone();
            updated.description = details.description.clone();
            let _ = self.store.upsert_tickets(&[updated]);
        }
        Ok(details)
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
        }
        Ok(())
    }
}
