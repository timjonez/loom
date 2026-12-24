use anyhow::Result;
use async_trait::async_trait;
use loom_core::models::Ticket;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Values for a plugin's [`ConfigField`]s, keyed by [`ConfigField::key`].
pub type PluginConfig = BTreeMap<String, String>;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TicketComment {
    pub author: String,
    pub body: String,
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TicketDetails {
    pub ticket_id: String,
    pub description: String,
    pub priority: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    pub due_date: Option<i64>,
    pub comments: Vec<TicketComment>,
}

impl TicketDetails {
    /// Details built only from what the last sync stored on the ticket.
    pub fn from_ticket(ticket: &Ticket) -> Self {
        Self {
            ticket_id: ticket.id.clone(),
            description: ticket.description.clone(),
            priority: ticket.priority.clone(),
            assignee: ticket.assignee.clone(),
            labels: ticket.labels.clone(),
            ..Default::default()
        }
    }
}

/// A setting a plugin needs from the user, rendered as a text input in Settings.
#[derive(Debug, Clone, Copy)]
pub struct ConfigField {
    pub key: &'static str,
    pub label: &'static str,
    pub placeholder: &'static str,
    /// Masked in the UI.
    pub secret: bool,
    /// The plugin can't connect until this field is non-empty.
    pub required: bool,
}

/// An issue tracker integration. Register implementations in a
/// [`TrackerRegistry`](crate::TrackerRegistry) to make them selectable.
pub trait TrackerPlugin: Send + Sync {
    /// Stable id stored on synced tickets (`Ticket::provider`) and in
    /// `trackers.json`. Changing it orphans existing tickets and settings.
    fn id(&self) -> &'static str;

    /// Short name shown on badges and banners, e.g. "Linear".
    fn name(&self) -> &'static str;

    /// Name shown in the Settings platform picker.
    fn settings_label(&self) -> &'static str {
        self.name()
    }

    fn config_fields(&self) -> &'static [ConfigField];

    /// Builds a client, or `None` if `config` is incomplete.
    fn connect(&self, config: &PluginConfig) -> Option<Box<dyn TrackerClient>>;

    fn is_configured(&self, config: &PluginConfig) -> bool {
        self.config_fields()
            .iter()
            .filter(|f| f.required)
            .all(|f| config.get(f.key).is_some_and(|v| !v.trim().is_empty()))
    }

    /// Reads this plugin's settings from the top-level keys of a
    /// `trackers.json` written before trackers were plugins.
    fn legacy_config(&self, _legacy: &Map<String, Value>) -> Option<PluginConfig> {
        None
    }
}

/// A connected tracker.
#[async_trait]
pub trait TrackerClient: Send + Sync {
    async fn fetch_tickets(&self) -> Result<Vec<Ticket>>;

    async fn fetch_ticket_details(&self, ticket: &Ticket) -> Result<TicketDetails> {
        Ok(TicketDetails::from_ticket(ticket))
    }

    async fn post_comment(&self, ticket: &Ticket, body: &str) -> Result<()>;
}

/// Copies non-empty string values of `legacy` into a [`PluginConfig`], mapping
/// each `(legacy_key, field_key)` pair. Returns `None` if nothing was found.
pub fn config_from_legacy(
    legacy: &Map<String, Value>,
    mapping: &[(&str, &str)],
) -> Option<PluginConfig> {
    let config: PluginConfig = mapping
        .iter()
        .filter_map(|(legacy_key, key)| {
            legacy
                .get(*legacy_key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| (key.to_string(), s.to_string()))
        })
        .collect();
    (!config.is_empty()).then_some(config)
}
