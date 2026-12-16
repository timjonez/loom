//! Reaching a host's Rex server: its Unix socket here, or for an SSH host,
//! the remote socket forwarded to one here over Loom's shared ssh master.

use anyhow::{Context, Result, anyhow, bail};
use loom_core::hosts::{ssh_master_opts, ssh_target};
use loom_core::models::{Host, HostKind};
use serde_json::Value;
use std::io::ErrorKind;
use std::path::PathBuf;
use tokio::net::UnixStream;
use tokio::process::Command;

/// Why a host can't be reached through Rex.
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

/// Starts the host's Rex server if needed and returns a local socket path
/// that reaches it.
pub async fn server_socket(host: &Host) -> Result<PathBuf, LinkError> {
    match host.kind {
        HostKind::Local => local_socket().await,
        HostKind::Ssh => remote_socket(host).await,
    }
}

async fn local_socket() -> Result<PathBuf, LinkError> {
    let out = match Command::new("rex").args(["server", "start", "--json"]).output().await {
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

async fn remote_socket(host: &Host) -> Result<PathBuf, LinkError> {
    let target = ssh_target(host).ok_or_else(|| LinkError::Other(anyhow!("no ssh target")))?;
    let local = forward_path(&host.id).map_err(LinkError::Other)?;
    if UnixStream::connect(&local).await.is_ok() {
        return Ok(local);
    }

    let out = Command::new("ssh")
        .args(ssh_master_opts())
        .args(["-o", "BatchMode=yes", &target])
        .arg("command -v rex >/dev/null || exit 127; rex server start --json")
        .output()
        .await
        .context("run ssh")
        .map_err(LinkError::Other)?;
    match out.status.code() {
        Some(0) => {}
        Some(127) => return Err(LinkError::NotInstalled),
        _ => {
            return Err(LinkError::Other(anyhow!(
                "ssh {target} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    }
    let remote = endpoint_path(&out.stdout).map_err(LinkError::Other)?;

    let _ = std::fs::remove_file(&local);
    let out = Command::new("ssh")
        .args(ssh_master_opts())
        .args(["-O", "forward", "-L"])
        .arg(format!("{}:{}", local.display(), remote.display()))
        .arg(&target)
        .output()
        .await
        .context("run ssh -O forward")
        .map_err(LinkError::Other)?;
    if !out.status.success() {
        return Err(LinkError::Other(anyhow!(
            "couldn't forward the Rex socket from {target}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(local)
}

/// The socket path from `rex server start --json`'s `endpoint`.
fn endpoint_path(json: &[u8]) -> Result<PathBuf> {
    let v: Value = serde_json::from_slice(json).context("parse rex server status")?;
    let endpoint = v["endpoint"].as_str().context("rex server status has no endpoint")?;
    match endpoint.strip_prefix("unix://") {
        Some(path) => Ok(PathBuf::from(path)),
        None => bail!("unsupported Rex endpoint {endpoint}"),
    }
}

/// Where a host's forwarded socket lives: a directory only this user can use.
fn forward_path(host_id: &str) -> Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("loom");
    std::fs::create_dir_all(&dir).context("create socket directory")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let safe: String = host_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    Ok(dir.join(format!("rex-{safe}.sock")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_unix_endpoint() {
        let p = endpoint_path(br#"{"endpoint":"unix:///run/user/1000/rex/server.sock"}"#).unwrap();
        assert_eq!(p, PathBuf::from("/run/user/1000/rex/server.sock"));
        assert!(endpoint_path(br#"{"endpoint":"https://x"}"#).is_err());
    }
}
