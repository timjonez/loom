use crate::plugin::{PluginConfig, TicketDetails, TrackerClient, TrackerPlugin};
use crate::registry::TrackerRegistry;
use anyhow::Result;
use loom_core::models::{DEFAULT_PROFILE_ID, Ticket};
use loom_core::store::SqliteStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// `active_provider` value that turns ticket syncing off.
pub const DISABLED_PROVIDER: &str = "none";

static EMPTY_CONFIG: PluginConfig = BTreeMap::new();

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackerSettings {
    /// Id of the active tracker plugin; only one is active at a time.
    /// [`DISABLED_PROVIDER`] turns syncing off, and a missing value means the
    /// first configured plugin is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_provider: Option<String>,
    /// Per-plugin settings, keyed by plugin id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugins: BTreeMap<String, PluginConfig>,
    /// Background sync interval. Defaults to 10 minutes; 0 disables it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_interval_minutes: Option<u64>,
    /// Per-profile tracker settings for non-default profiles, keyed by profile id.
    /// The `"default"` profile uses the top-level fields above for backwards
    /// compatibility with existing `trackers.json` files.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, TrackerSettings>,
}

impl TrackerSettings {
    /// Returns the effective tracker settings for `profile_id`.
    /// For `"default"`, returns the top-level settings (without nested `profiles`).
    pub fn for_profile(&self, profile_id: &str) -> TrackerSettings {
        if profile_id.is_empty() || profile_id == DEFAULT_PROFILE_ID {
            TrackerSettings {
                active_provider: self.active_provider.clone(),
                plugins: self.plugins.clone(),
                sync_interval_minutes: self.sync_interval_minutes,
                profiles: BTreeMap::new(),
            }
        } else {
            self.profiles.get(profile_id).cloned().unwrap_or_default()
        }
    }

    /// Updates the tracker settings for `profile_id` without disturbing other profiles.
    pub fn set_for_profile(&mut self, profile_id: &str, mut cfg: TrackerSettings) {
        cfg.profiles.clear();
        if profile_id.is_empty() || profile_id == DEFAULT_PROFILE_ID {
            self.active_provider = cfg.active_provider;
            self.plugins = cfg.plugins;
            self.sync_interval_minutes = cfg.sync_interval_minutes;
        } else {
            self.profiles.insert(profile_id.to_string(), cfg);
        }
    }

    /// Removes per-profile overrides when a non-default profile is deleted.
    pub fn remove_profile(&mut self, profile_id: &str) {
        if profile_id != DEFAULT_PROFILE_ID {
            self.profiles.remove(profile_id);
        }
    }
    pub fn config(&self, plugin_id: &str) -> &PluginConfig {
        self.plugins.get(plugin_id).unwrap_or(&EMPTY_CONFIG)
    }

    pub fn resolved_provider<'r>(
        &self,
        registry: &'r TrackerRegistry,
    ) -> Option<&'r Arc<dyn TrackerPlugin>> {
        match self.active_provider.as_deref() {
            Some("") | Some(DISABLED_PROVIDER) => None,
            Some(id) => registry.get(id),
            None => registry
                .plugins()
                .iter()
                .find(|p| p.is_configured(self.config(p.id()))),
        }
    }

    pub fn sync_interval(&self) -> Option<std::time::Duration> {
        match self.sync_interval_minutes.unwrap_or(10) {
            0 => None,
            m => Some(std::time::Duration::from_secs(m * 60)),
        }
    }

    pub fn load(path: impl AsRef<Path>, registry: &TrackerRegistry) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| Self::parse(&s, registry))
            .unwrap_or_default()
    }

    /// Parses `trackers.json`, folding settings from pre-plugin files into
    /// [`Self::plugins`] via [`TrackerPlugin::legacy_config`].
    pub fn parse(raw: &str, registry: &TrackerRegistry) -> Option<Self> {
        let value: Value = serde_json::from_str(raw).ok()?;
        let mut settings: Self = serde_json::from_value(value.clone()).ok()?;
        if let Value::Object(legacy) = &value {
            for plugin in registry.plugins() {
                if settings.plugins.contains_key(plugin.id()) {
                    continue;
                }
                if let Some(config) = plugin.legacy_config(legacy) {
                    settings.plugins.insert(plugin.id().to_string(), config);
                }
            }
        }
        Some(settings)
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

struct ActiveTracker {
    plugin: Arc<dyn TrackerPlugin>,
    client: Box<dyn TrackerClient>,
}

pub struct TrackerSyncService {
    store: SqliteStore,
    profile_id: String,
    active: Option<ActiveTracker>,
}

impl TrackerSyncService {
    pub fn from_settings(
        store: SqliteStore,
        registry: &TrackerRegistry,
        cfg: &TrackerSettings,
    ) -> Self {
        Self::for_profile(store, registry, cfg, DEFAULT_PROFILE_ID)
    }

    pub fn for_profile(
        store: SqliteStore,
        registry: &TrackerRegistry,
        cfg: &TrackerSettings,
        profile_id: impl Into<String>,
    ) -> Self {
        let profile_id = profile_id.into();
        let effective = cfg.for_profile(&profile_id);
        let active = effective.resolved_provider(registry).and_then(|plugin| {
            plugin
                .connect(effective.config(plugin.id()))
                .map(|client| ActiveTracker {
                    plugin: plugin.clone(),
                    client,
                })
        });
        Self {
            store,
            profile_id,
            active,
        }
    }

    pub fn is_configured(&self) -> bool {
        self.active.is_some()
    }

    pub fn provider(&self) -> Option<&Arc<dyn TrackerPlugin>> {
        self.active.as_ref().map(|a| &a.plugin)
    }

    /// The active client, if `ticket` came from the active plugin.
    fn client_for(&self, ticket: &Ticket) -> Option<&dyn TrackerClient> {
        self.active
            .as_ref()
            .filter(|a| a.plugin.id() == ticket.provider)
            .map(|a| a.client.as_ref())
    }

    /// Fetches from the active tracker, then writes all tickets in one
    /// transaction so the store lock is never held across network I/O.
    pub async fn sync_all(&self) -> Result<usize> {
        let mut tickets = match &self.active {
            Some(active) => active.client.fetch_tickets().await?,
            None => Vec::new(),
        };
        for t in &mut tickets {
            t.profile_id = self.profile_id.clone();
        }
        self.store.upsert_tickets(&tickets)?;
        Ok(tickets.len())
    }

    pub async fn fetch_ticket_details(&self, ticket: &Ticket) -> Result<TicketDetails> {
        let details = match self.client_for(ticket) {
            Some(client) => client.fetch_ticket_details(ticket).await?,
            None => TicketDetails::from_ticket(ticket),
        };
        if !details.description.is_empty() && details.description != ticket.description {
            let mut updated = ticket.clone();
            updated.description = details.description.clone();
            let _ = self.store.upsert_tickets(&[updated]);
        }
        Ok(details)
    }

    pub async fn post_comment(&self, ticket: &Ticket, body: &str) -> Result<()> {
        match self.client_for(ticket) {
            Some(client) => client.post_comment(ticket, body).await,
            None => anyhow::bail!("no {} tracker is set up", ticket.provider),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{ConfigField, config_from_legacy};
    use async_trait::async_trait;
    use serde_json::Map;

    struct FakeClient;

    #[async_trait]
    impl TrackerClient for FakeClient {
        async fn fetch_tickets(&self) -> Result<Vec<Ticket>> {
            Ok(Vec::new())
        }
        async fn post_comment(&self, _: &Ticket, _: &str) -> Result<()> {
            Ok(())
        }
    }

    struct FakePlugin(&'static str);

    impl TrackerPlugin for FakePlugin {
        fn id(&self) -> &'static str {
            self.0
        }
        fn name(&self) -> &'static str {
            self.0
        }
        fn config_fields(&self) -> &'static [ConfigField] {
            &[ConfigField {
                key: "token",
                label: "Token",
                placeholder: "",
                secret: true,
                required: true,
            }]
        }
        fn connect(&self, config: &PluginConfig) -> Option<Box<dyn TrackerClient>> {
            self.is_configured(config)
                .then(|| Box::new(FakeClient) as Box<dyn TrackerClient>)
        }
        fn legacy_config(&self, legacy: &Map<String, Value>) -> Option<PluginConfig> {
            let key = format!("{}_token", self.0);
            config_from_legacy(legacy, &[(key.as_str(), "token")])
        }
    }

    fn registry() -> TrackerRegistry {
        TrackerRegistry::new()
            .with(FakePlugin("alpha"))
            .with(FakePlugin("beta"))
    }

    #[test]
    fn resolves_single_active_provider() {
        let reg = registry();
        let inferred = TrackerSettings::parse(r#"{ "beta_token": "tok" }"#, &reg).unwrap();
        assert_eq!(
            inferred.config("beta").get("token").map(String::as_str),
            Some("tok")
        );
        assert_eq!(
            inferred.resolved_provider(&reg).map(|p| p.id()),
            Some("beta")
        );

        let explicit = TrackerSettings {
            active_provider: Some("alpha".into()),
            ..inferred.clone()
        };
        assert_eq!(
            explicit.resolved_provider(&reg).map(|p| p.id()),
            Some("alpha")
        );
        assert!(
            !TrackerSyncService::from_settings(
                SqliteStore::open_in_memory().unwrap(),
                &reg,
                &explicit
            )
            .is_configured()
        );

        let disabled = TrackerSettings {
            active_provider: Some(DISABLED_PROVIDER.into()),
            ..inferred
        };
        assert!(disabled.resolved_provider(&reg).is_none());
    }

    #[test]
    fn plugin_settings_take_precedence_over_legacy_keys() {
        let reg = registry();
        let raw = r#"{
            "active_provider": "alpha",
            "alpha_token": "old",
            "plugins": { "alpha": { "token": "new" } }
        }"#;
        let settings = TrackerSettings::parse(raw, &reg).unwrap();
        assert_eq!(
            settings.config("alpha").get("token").map(String::as_str),
            Some("new")
        );

        let round_trip = serde_json::to_value(&settings).unwrap();
        assert!(round_trip.get("alpha_token").is_none());
    }

    #[test]
    fn tracker_settings_scopes_by_profile_without_breaking_default() {
        let reg = registry();
        let mut settings = TrackerSettings::parse(
            r#"{ "active_provider": "alpha", "plugins": { "alpha": { "token": "def-tok" } } }"#,
            &reg,
        )
        .unwrap();

        let mut work_cfg = TrackerSettings {
            active_provider: Some("beta".into()),
            sync_interval_minutes: Some(5),
            ..Default::default()
        };
        work_cfg
            .plugins
            .insert("beta".into(), BTreeMap::from([("token".into(), "work-tok".into())]));
        settings.set_for_profile("work", work_cfg);

        assert_eq!(
            settings
                .for_profile(DEFAULT_PROFILE_ID)
                .resolved_provider(&reg)
                .map(|p| p.id()),
            Some("alpha")
        );
        assert_eq!(
            settings
                .for_profile("work")
                .resolved_provider(&reg)
                .map(|p| p.id()),
            Some("beta")
        );
        assert_eq!(
            settings.for_profile("work").config("beta").get("token").map(String::as_str),
            Some("work-tok")
        );
        assert!(settings.for_profile("other").resolved_provider(&reg).is_none());

        settings.remove_profile("work");
        assert!(settings.for_profile("work").resolved_provider(&reg).is_none());
    }
}
