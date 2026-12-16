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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackerChoice {
    None,
    Linear,
    Huly,
}

impl TrackerChoice {
    pub fn as_provider(self) -> Option<TicketProvider> {
        match self {
            TrackerChoice::None => None,
            TrackerChoice::Linear => Some(TicketProvider::Linear),
            TrackerChoice::Huly => Some(TicketProvider::Huly),
        }
    }

    pub fn from_provider(p: Option<TicketProvider>) -> Self {
        match p {
            None => TrackerChoice::None,
            Some(TicketProvider::Linear) => TrackerChoice::Linear,
            Some(TicketProvider::Huly) => TrackerChoice::Huly,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackerSettings {
    /// Active ticketing platform. Only one platform is active at a time.
    /// `None` here means legacy config without this field (auto-inferred).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_provider: Option<TrackerChoice>,
    pub linear_api_key: Option<String>,
    pub huly_url: Option<String>,
    pub huly_workspace: Option<String>,
    pub huly_token: Option<String>,
    /// Background sync interval. Defaults to 10 minutes; 0 disables it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_interval_minutes: Option<u64>,
}

impl TrackerSettings {
    /// Resolves the single active provider, falling back to inferring from
    /// populated credentials for legacy `trackers.json` files.
    pub fn resolved_provider(&self) -> Option<TicketProvider> {
        if let Some(choice) = self.active_provider {
            return choice.as_provider();
        }
        let has_huly = self.huly_url.as_deref().is_some_and(|s| !s.is_empty())
            && self
                .huly_workspace
                .as_deref()
                .is_some_and(|s| !s.is_empty())
            && self.huly_token.as_deref().is_some_and(|s| !s.is_empty());
        if has_huly {
            return Some(TicketProvider::Huly);
        }
        if self
            .linear_api_key
            .as_deref()
            .is_some_and(|s| !s.is_empty())
        {
            return Some(TicketProvider::Linear);
        }
        None
    }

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

enum ActiveClient {
    Linear(LinearClient),
    Huly(HulyClient),
}

pub struct TrackerSyncService {
    store: SqliteStore,
    client: Option<ActiveClient>,
}

impl TrackerSyncService {
    pub fn from_settings(store: SqliteStore, cfg: &TrackerSettings) -> Self {
        let client = match cfg.resolved_provider() {
            Some(TicketProvider::Linear) => cfg
                .linear_api_key
                .as_ref()
                .filter(|k| !k.is_empty())
                .map(|k| ActiveClient::Linear(LinearClient::new(k.clone()))),
            Some(TicketProvider::Huly) => {
                match (&cfg.huly_url, &cfg.huly_workspace, &cfg.huly_token) {
                    (Some(u), Some(w), Some(t))
                        if !u.is_empty() && !w.is_empty() && !t.is_empty() =>
                    {
                        Some(ActiveClient::Huly(HulyClient::new(HulyConfig {
                            base_url: u.clone(),
                            workspace: w.clone(),
                            token: t.clone(),
                        })))
                    }
                    _ => None,
                }
            }
            None => None,
        };
        Self { store, client }
    }

    pub fn is_configured(&self) -> bool {
        self.client.is_some()
    }

    pub fn provider(&self) -> Option<TicketProvider> {
        match &self.client {
            Some(ActiveClient::Linear(_)) => Some(TicketProvider::Linear),
            Some(ActiveClient::Huly(_)) => Some(TicketProvider::Huly),
            None => None,
        }
    }

    /// Fetches from the active tracker, then writes all tickets in one
    /// transaction so the store lock is never held across network I/O.
    pub async fn sync_all(&self) -> Result<usize> {
        let tickets = match &self.client {
            Some(ActiveClient::Linear(linear)) => linear.fetch_active_issues().await?,
            Some(ActiveClient::Huly(huly)) => huly.fetch_issues().await?,
            None => Vec::new(),
        };
        self.store.upsert_tickets(&tickets)?;
        Ok(tickets.len())
    }

    pub async fn fetch_ticket_details(&self, ticket: &Ticket) -> Result<TicketDetails> {
        let details = match (&self.client, ticket.provider) {
            (Some(ActiveClient::Huly(huly)), TicketProvider::Huly) => {
                huly.fetch_issue_details(ticket).await?
            }
            _ => TicketDetails {
                ticket_id: ticket.id.clone(),
                description: ticket.description.clone(),
                priority: ticket.priority.clone(),
                assignee: ticket.assignee.clone(),
                labels: ticket.labels.clone(),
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
        match (&self.client, ticket.provider) {
            (Some(ActiveClient::Linear(linear)), TicketProvider::Linear) => {
                linear.post_comment(ext_id, body).await?;
            }
            (Some(ActiveClient::Huly(huly)), TicketProvider::Huly) => {
                huly.post_comment(ext_id, body).await?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_single_active_provider_and_infers_legacy() {
        let legacy_huly = TrackerSettings {
            active_provider: None,
            linear_api_key: Some("lin_123".into()),
            huly_url: Some("https://huly.example.com".into()),
            huly_workspace: Some("ksm".into()),
            huly_token: Some("tok".into()),
            sync_interval_minutes: None,
        };
        assert_eq!(legacy_huly.resolved_provider(), Some(TicketProvider::Huly));

        let explicit_linear = TrackerSettings {
            active_provider: Some(TrackerChoice::Linear),
            ..legacy_huly.clone()
        };
        assert_eq!(
            explicit_linear.resolved_provider(),
            Some(TicketProvider::Linear)
        );

        let disabled = TrackerSettings {
            active_provider: Some(TrackerChoice::None),
            ..legacy_huly
        };
        assert_eq!(disabled.resolved_provider(), None);
    }
}
