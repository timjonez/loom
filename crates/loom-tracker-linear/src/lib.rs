mod client;

pub use client::LinearClient;

use anyhow::Result;
use async_trait::async_trait;
use loom_core::models::Ticket;
use loom_tracker::{ConfigField, PluginConfig, TrackerClient, TrackerPlugin, config_from_legacy};
use serde_json::{Map, Value};

const API_KEY: &str = "api_key";

/// Linear issue tracker, via its GraphQL API.
pub struct LinearPlugin;

impl LinearPlugin {
    pub const ID: &'static str = "linear";
}

impl TrackerPlugin for LinearPlugin {
    fn id(&self) -> &'static str {
        Self::ID
    }

    fn name(&self) -> &'static str {
        "Linear"
    }

    fn config_fields(&self) -> &'static [ConfigField] {
        &[ConfigField {
            key: API_KEY,
            label: "Linear API Key",
            placeholder: "lin_api_…",
            secret: true,
            required: true,
        }]
    }

    fn connect(&self, config: &PluginConfig) -> Option<Box<dyn TrackerClient>> {
        let key = config
            .get(API_KEY)
            .map(|k| k.trim())
            .filter(|k| !k.is_empty())?;
        Some(Box::new(LinearClient::new(key.to_string())))
    }

    fn legacy_config(&self, legacy: &Map<String, Value>) -> Option<PluginConfig> {
        config_from_legacy(legacy, &[("linear_api_key", API_KEY)])
    }
}

#[async_trait]
impl TrackerClient for LinearClient {
    async fn fetch_tickets(&self) -> Result<Vec<Ticket>> {
        self.fetch_active_issues().await
    }

    async fn post_comment(&self, ticket: &Ticket, body: &str) -> Result<()> {
        match ticket.external_id.as_deref() {
            Some(issue_id) => LinearClient::post_comment(self, issue_id, body).await,
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_tracker::{TrackerRegistry, TrackerSettings};

    #[test]
    fn migrates_legacy_api_key() {
        let reg = TrackerRegistry::new().with(LinearPlugin);
        let settings = TrackerSettings::parse(r#"{ "linear_api_key": "lin_123" }"#, &reg).unwrap();
        assert_eq!(
            settings
                .config(LinearPlugin::ID)
                .get(API_KEY)
                .map(String::as_str),
            Some("lin_123")
        );
        assert_eq!(
            settings.resolved_provider(&reg).map(|p| p.id()),
            Some(LinearPlugin::ID)
        );
    }
}
