//! Reverse-forwards Loom's local Unix control socket onto SSH hosts over
//! Loom's shared SSH ControlMaster so remote sessions can reach `loom` CLI
//! and `loom mcp` identically to local sessions.

use anyhow::{Context, Result, bail};
use loom_core::hosts::{ssh_master_opts, ssh_target};
use loom_core::models::{Host, HostKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::process::Command;
use tokio::sync::Mutex;

/// Tracks active reverse-forwarded control sockets per SSH host id.
#[derive(Default)]
pub struct SshControlForwards {
    by_host: Mutex<HashMap<String, PathBuf>>,
}

impl SshControlForwards {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drops the cached reverse-forward entry for `host_id` so the next
    /// [`Self::ensure`] re-establishes it on a rebuilt SSH ControlMaster.
    pub async fn invalidate(&self, host_id: &str) {
        self.by_host.lock().await.remove(host_id);
    }

    /// Ensures Loom's `local_sock` is reverse-forwarded onto `host` and
    /// returns the remote socket path to export as `LOOM_CONTROL_SOCK`.
    pub async fn ensure(&self, host: &Host, local_sock: &Path) -> Result<PathBuf> {
        if host.kind != HostKind::Ssh {
            bail!("reverse control forwarding only applies to SSH hosts");
        }
        let target = ssh_target(host).context("missing ssh target")?;

        let mut map = self.by_host.lock().await;
        if let Some(cached) = map.get(&host.id)
            && is_forward_alive(&target, cached).await
        {
            return Ok(cached.clone());
        }

        let remote_sock = prepare_remote_socket_path(&target).await?;
        let forward_spec = format!("{}:{}", remote_sock.display(), local_sock.display());

        // Best-effort cancel in case an older master connection still holds this forward.
        let _ = Command::new("ssh")
            .args(ssh_master_opts())
            .args(["-o", "BatchMode=yes", "-O", "cancel", "-R", &forward_spec, &target])
            .output()
            .await;

        let out = Command::new("ssh")
            .args(ssh_master_opts())
            .args(["-o", "BatchMode=yes", "-O", "forward", "-R", &forward_spec, &target])
            .output()
            .await
            .context("run ssh -O forward -R")?;
        if !out.status.success() {
            bail!(
                "couldn't reverse-forward control socket to {target}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }

        map.insert(host.id.clone(), remote_sock.clone());
        Ok(remote_sock)
    }
}

async fn is_forward_alive(target: &str, remote_sock: &Path) -> bool {
    let check = Command::new("ssh")
        .args(ssh_master_opts())
        .args(["-o", "BatchMode=yes", "-O", "check", target])
        .output()
        .await;
    if !check.is_ok_and(|o| o.status.success()) {
        return false;
    }
    let test_cmd = format!(
        "test -S {}",
        crate::command::shell_quote(&remote_sock.to_string_lossy())
    );
    Command::new("ssh")
        .args(ssh_master_opts())
        .args(["-o", "BatchMode=yes", target, &test_cmd])
        .output()
        .await
        .is_ok_and(|o| o.status.success())
}

async fn prepare_remote_socket_path(target: &str) -> Result<PathBuf> {
    let script = r#"d="${XDG_RUNTIME_DIR:-/tmp/loom-$(id -u)}/loom"; mkdir -p "$d" && chmod 700 "$d" && rm -f "$d/control.sock" && printf '%s\n' "$d/control.sock""#;
    let out = Command::new("ssh")
        .args(ssh_master_opts())
        .args(["-o", "BatchMode=yes", target, script])
        .output()
        .await
        .context("prepare remote control socket path")?;
    if !out.status.success() {
        bail!(
            "ssh {target} failed preparing control socket dir: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        bail!("remote host {target} returned empty control socket path");
    }
    Ok(PathBuf::from(path))
}
