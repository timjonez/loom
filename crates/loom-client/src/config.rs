//! Persistent client server list (`~/.config/loom/servers.json`) and
//! `loom://pair?...` URI parsing.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteServerEntry {
    /// Stable key for this server (typically `loomd`'s `server_id` or `device_id`).
    pub id: String,
    pub name: String,
    /// `host:port` (or `[ipv6]:port`) of the remote `loomd` WSS gateway.
    pub address: String,
    /// Expected SHA-256 hex fingerprint (64 lowercase hex chars) of the leaf cert.
    pub fingerprint: String,
    /// Bearer token returned by `pair`.
    pub token: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Profile id this remote server belongs to (defaults to `"default"`).
    #[serde(default = "loom_core::models::default_profile_id")]
    pub profile_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServersConfig {
    /// Whether to connect to the local `loomd` Unix socket automatically.
    #[serde(default = "default_true")]
    pub use_local: bool,
    /// Optional override for the local Unix socket path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_socket: Option<PathBuf>,
    #[serde(default)]
    pub remote: Vec<RemoteServerEntry>,
}

impl Default for ServersConfig {
    fn default() -> Self {
        Self {
            use_local: true,
            local_socket: None,
            remote: Vec::new(),
        }
    }
}

impl ServersConfig {
    pub fn default_path() -> PathBuf {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".config/loom/servers.json"))
            .unwrap_or_else(|| PathBuf::from("/tmp/loom-servers.json"))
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
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPairingUri {
    pub address: String,
    pub fingerprint: String,
    pub code: String,
    pub server_name: String,
}

/// Parses a `loom://pair?h=<host>&p=<port>&fp=<hex>&c=<code>&n=<name>` URI.
pub fn parse_pairing_uri(uri: &str) -> Result<ParsedPairingUri> {
    let trimmed = uri.trim();
    let query = trimmed
        .strip_prefix("loom://pair?")
        .context("pairing URI must start with `loom://pair?`")?;
    let mut host = None;
    let mut port = None;
    let mut fp = None;
    let mut code = None;
    let mut name = None;

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let val = percent_decode(v)?;
        match k {
            "h" => host = Some(val),
            "p" => port = Some(val),
            "fp" => fp = Some(val.to_ascii_lowercase()),
            "c" => code = Some(val),
            "n" => name = Some(val),
            _ => {}
        }
    }

    let host = host.filter(|s| !s.is_empty()).context("missing `h` (host)")?;
    let port: u16 = port
        .context("missing `p` (port)")?
        .parse()
        .context("invalid port")?;
    let fingerprint = fp
        .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .context("invalid or missing `fp` (64-char SHA-256 hex)")?;
    let code = code.filter(|s| !s.is_empty()).context("missing `c` (code)")?;
    let server_name = name.filter(|s| !s.is_empty()).unwrap_or_else(|| host.clone());

    let address = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };

    Ok(ParsedPairingUri {
        address,
        fingerprint,
        code,
        server_name,
    })
}

fn percent_decode(input: &str) -> Result<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                bail!("truncated percent-encoding");
            }
            let hex_str = std::str::from_utf8(&bytes[i + 1..i + 3])?;
            let b = u8::from_str_radix(hex_str, 16).context("invalid percent-encoding")?;
            out.push(b);
            i += 3;
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).context("invalid UTF-8 in pairing URI")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pairing_uri_v4_and_v6() {
        let fp = "a".repeat(64);
        let uri = format!("loom://pair?h=100.64.0.5&p=7520&fp={fp}&c=ABCD2345&n=my%20laptop");
        let parsed = parse_pairing_uri(&uri).unwrap();
        assert_eq!(parsed.address, "100.64.0.5:7520");
        assert_eq!(parsed.fingerprint, fp);
        assert_eq!(parsed.code, "ABCD2345");
        assert_eq!(parsed.server_name, "my laptop");

        let v6 = format!("loom://pair?h=fd7a:115c::1&p=7520&fp={fp}&c=WXYZ6789&n=box");
        let parsed_v6 = parse_pairing_uri(&v6).unwrap();
        assert_eq!(parsed_v6.address, "[fd7a:115c::1]:7520");
    }
}
