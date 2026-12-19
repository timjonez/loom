mod client;

pub use client::{HulyClient, HulyConfig, render_prosemirror_or_plain};

use anyhow::Result;
use async_trait::async_trait;
use loom_core::models::Ticket;
use loom_tracker::{
    ConfigField, PluginConfig, TicketDetails, TrackerClient, TrackerPlugin, config_from_legacy,
};
use serde_json::{Map, Value};

const URL: &str = "url";
const WORKSPACE: &str = "workspace";
const TOKEN: &str = "token";

/// Self-hosted Huly, via its REST transactor API.
pub struct HulyPlugin;

impl HulyPlugin {
    pub const ID: &'static str = "huly";
}

impl TrackerPlugin for HulyPlugin {
    fn id(&self) -> &'static str {
        Self::ID
    }

    fn name(&self) -> &'static str {
        "Huly"
    }

    fn settings_label(&self) -> &'static str {
        "Self-hosted Huly"
    }

    fn config_fields(&self) -> &'static [ConfigField] {
        &[
            ConfigField {
                key: URL,
                label: "Huly Base URL",
                placeholder: "https://huly.yourdomain.com",
                secret: false,
                required: true,
            },
            ConfigField {
                key: WORKSPACE,
                label: "Huly Workspace",
                placeholder: "workspace-slug",
                secret: false,
                required: true,
            },
            ConfigField {
                key: TOKEN,
                label: "Huly Token",
                placeholder: "Bearer API token",
                secret: true,
                required: true,
            },
        ]
    }

    fn connect(&self, config: &PluginConfig) -> Option<Box<dyn TrackerClient>> {
        let get = |key| {
            config
                .get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        Some(Box::new(HulyClient::new(HulyConfig {
            base_url: get(URL)?,
            workspace: get(WORKSPACE)?,
            token: get(TOKEN)?,
        })))
    }

    fn legacy_config(&self, legacy: &Map<String, Value>) -> Option<PluginConfig> {
        config_from_legacy(
            legacy,
            &[
                ("huly_url", URL),
                ("huly_workspace", WORKSPACE),
                ("huly_token", TOKEN),
            ],
        )
    }
}

#[async_trait]
impl TrackerClient for HulyClient {
    async fn fetch_tickets(&self) -> Result<Vec<Ticket>> {
        self.fetch_issues().await
    }

    async fn fetch_ticket_details(&self, ticket: &Ticket) -> Result<TicketDetails> {
        self.fetch_issue_details(ticket).await
    }

    async fn post_comment(&self, ticket: &Ticket, body: &str) -> Result<()> {
        match ticket.external_id.as_deref() {
            Some(issue_id) => HulyClient::post_comment(self, issue_id, body).await,
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_tracker::{TrackerRegistry, TrackerSettings};

    #[test]
    fn migrates_legacy_settings_only_when_complete_enough_to_connect() {
        let reg = TrackerRegistry::new().with(HulyPlugin);
        let raw = r#"{
            "huly_url": "https://huly.example.com",
            "huly_workspace": "ksm",
            "huly_token": "tok"
        }"#;
        let settings = TrackerSettings::parse(raw, &reg).unwrap();
        assert_eq!(
            settings.resolved_provider(&reg).map(|p| p.id()),
            Some(HulyPlugin::ID)
        );
        assert!(
            HulyPlugin
                .connect(settings.config(HulyPlugin::ID))
                .is_some()
        );

        let partial =
            TrackerSettings::parse(r#"{ "huly_url": "https://huly.example.com" }"#, &reg).unwrap();
        assert!(partial.resolved_provider(&reg).is_none());
        assert!(HulyPlugin.connect(partial.config(HulyPlugin::ID)).is_none());
    }
}
