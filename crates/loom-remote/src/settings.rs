use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const DEFAULT_PORT: u16 = 7520;

/// Saved in `~/.config/loom/remote.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteSettings {
    pub enabled: bool,
    /// The address to listen on. `None` picks a Tailscale address, or else a
    /// private LAN one.
    pub bind_address: Option<String>,
    pub port: u16,
}

impl Default for RemoteSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_address: None,
            port: DEFAULT_PORT,
        }
    }
}

impl RemoteSettings {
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
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_off_on_the_default_port() {
        let s = RemoteSettings::default();
        assert!(!s.enabled);
        assert_eq!(s.port, DEFAULT_PORT);
        assert_eq!(s.bind_address, None);
    }

    #[test]
    fn round_trips_and_fills_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote.json");
        assert_eq!(RemoteSettings::load(&path), RemoteSettings::default());

        let s = RemoteSettings {
            enabled: true,
            bind_address: Some("100.64.0.1".into()),
            port: 9000,
        };
        s.save(&path).unwrap();
        assert_eq!(RemoteSettings::load(&path), s);

        std::fs::write(&path, r#"{"enabled":true}"#).unwrap();
        let partial = RemoteSettings::load(&path);
        assert!(partial.enabled);
        assert_eq!(partial.port, DEFAULT_PORT);
    }
}
