//! Auto-start helper for the local `loomd` server daemon.

use anyhow::{Result, bail};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const READY_TIMEOUT: Duration = Duration::from_secs(3);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Returns `true` if a `loomd` (or compatible control server) is already
/// accepting connections on `socket_path`.
pub fn is_daemon_running(socket_path: &Path) -> bool {
    UnixStream::connect(socket_path).is_ok()
}

/// Ensures a local `loomd` is listening on `socket_path`.
///
/// If nothing is listening yet, tries `systemctl --user start loomd.service`
/// (when installed) and otherwise spawns `loomd` detached from the current
/// process so it keeps running after `loom-desktop` exits.
pub fn ensure_local_daemon(socket_path: &Path) -> Result<()> {
    if is_daemon_running(socket_path) {
        return Ok(());
    }

    // Prefer systemd --user if the user unit is installed.
    let started_systemd = Command::new("systemctl")
        .args(["--user", "start", "loomd.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());

    if !started_systemd {
        let bin = find_loomd_binary();
        let mut cmd = Command::new(&bin);
        cmd.arg("--socket")
            .arg(socket_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Detach into its own session so closing loom-desktop doesn't SIGHUP loomd.
            unsafe {
                cmd.pre_exec(|| {
                    let _ = libc_setsid();
                    Ok(())
                });
            }
        }
        cmd.spawn().map_err(|e| {
            anyhow::anyhow!("failed to start local loomd ({}): {e}", bin.display())
        })?;
    }

    let deadline = Instant::now() + READY_TIMEOUT;
    while Instant::now() < deadline {
        if is_daemon_running(socket_path) {
            return Ok(());
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    bail!(
        "timed out waiting for local loomd to listen on {}",
        socket_path.display()
    )
}

fn find_loomd_binary() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("loomd");
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from("loomd")
}

#[cfg(unix)]
fn libc_setsid() -> i32 {
    unsafe extern "C" {
        fn setsid() -> i32;
    }
    unsafe { setsid() }
}
