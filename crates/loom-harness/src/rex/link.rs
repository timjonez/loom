//! Reaching the local host's Rex server Unix socket.

use anyhow::{Context, Result, anyhow, bail};
use loom_core::models::{Host, HostKind};
use serde_json::Value;
use std::io::ErrorKind;
use std::path::PathBuf;
use tokio::process::Command;

/// Why the local host can't be reached through Rex.
#[derive(Debug)]
pub enum LinkError {
    /// `rex` isn't installed on the host.
    NotInstalled,
    Other(anyhow::Error),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::NotInstalled => write!(f, "rex isn't installed"),
            LinkError::Other(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for LinkError {}

/// Starts the local Rex server if needed and returns its Unix socket path.
pub async fn server_socket(host: &Host) -> Result<PathBuf, LinkError> {
    if host.kind != HostKind::Local {
        return Err(LinkError::Other(anyhow!(
            "SSH hosts are retired; run loomd on the remote machine instead"
        )));
    }
    local_socket().await
}

/// Returns the current rebuild generation for `host`'s Rex link (always `0` for
/// local Rex).
pub fn current_generation(_host: &Host) -> u64 {
    0
}

/// Reconnects to the local Rex server socket.
pub async fn rebuild_server_socket(
    host: &Host,
    _failed_gen: Option<u64>,
) -> Result<PathBuf, LinkError> {
    server_socket(host).await
}

async fn local_socket() -> Result<PathBuf, LinkError> {
    let out = match Command::new("rex")
        .args(["server", "start", "--json"])
        .output()
        .await
    {
        Ok(out) => out,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(LinkError::NotInstalled),
        Err(e) => return Err(LinkError::Other(e.into())),
    };
    if !out.status.success() {
        return Err(LinkError::Other(anyhow!(
            "rex server start failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    endpoint_path(&out.stdout).map_err(LinkError::Other)
}

/// The socket path from `rex server start --json`'s `endpoint`.
fn endpoint_path(json: &[u8]) -> Result<PathBuf> {
    let v: Value = serde_json::from_slice(json).context("parse rex server status")?;
    let endpoint = v["endpoint"]
        .as_str()
        .context("rex server status has no endpoint")?;
    match endpoint.strip_prefix("unix://") {
        Some(path) => Ok(PathBuf::from(path)),
        None => bail!("unsupported Rex endpoint {endpoint}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_unix_endpoint() {
        let p =
            endpoint_path(br#"{"endpoint":"unix:///run/user/1000/rex/server.sock"}"#).unwrap();
        assert_eq!(p, PathBuf::from("/run/user/1000/rex/server.sock"));
        assert!(endpoint_path(br#"{"endpoint":"https://x"}"#).is_err());
    }
}
