//! Reaching a host's Rex server: its Unix socket here, or for an SSH host,
//! the remote socket forwarded to one here over Loom's shared ssh master.

use anyhow::{Context, Result, anyhow, bail};
use loom_core::hosts::{ssh_master_opts, ssh_target};
use loom_core::models::{Host, HostKind};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::Mutex;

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

struct SshOutput {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl SshOutput {
    fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Serializes forward setup per local socket path so concurrent callers for
/// the same SSH host cannot unlink each other's newly forwarded socket.
fn forward_lock(local: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<std::sync::Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    map.lock()
        .expect("rex forward locks")
        .entry(local.to_path_buf())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

async fn run_ssh(args: Vec<String>) -> Result<SshOutput> {
    let out = Command::new("ssh").args(&args).output().await?;
    Ok(SshOutput {
        code: out.status.code(),
        stdout: out.stdout,
        stderr: out.stderr,
    })
}

async fn remote_socket(host: &Host) -> Result<PathBuf, LinkError> {
    let target = ssh_target(host).ok_or_else(|| LinkError::Other(anyhow!("no ssh target")))?;
    let local = forward_path(&host.id).map_err(LinkError::Other)?;
    remote_socket_with(&target, &local, run_ssh).await
}

async fn remote_socket_with<F, Fut>(
    target: &str,
    local: &Path,
    ssh: F,
) -> Result<PathBuf, LinkError>
where
    F: Fn(Vec<String>) -> Fut,
    Fut: Future<Output = Result<SshOutput>>,
{
    let lock = forward_lock(local);
    let _guard = lock.lock().await;

    if UnixStream::connect(local).await.is_ok() {
        return Ok(local.to_path_buf());
    }

    let mut start_args = ssh_master_opts();
    start_args.extend([
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        target.to_string(),
        "command -v rex >/dev/null || exit 127; rex server start --json".to_string(),
    ]);
    let out = ssh(start_args)
        .await
        .context("run ssh")
        .map_err(LinkError::Other)?;
    match out.code {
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
    let forward_spec = format!("{}:{}", local.display(), remote.display());

    // Best-effort cancel before removing and re-forwarding: if the shared SSH
    // master still tracks this `-L` forward after the local socket file was
    // unlinked, `ssh -O forward` silently exits 0 without rebinding the path.
    let mut cancel_args = ssh_master_opts();
    cancel_args.extend([
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-O".to_string(),
        "cancel".to_string(),
        "-L".to_string(),
        forward_spec.clone(),
        target.to_string(),
    ]);
    let _ = ssh(cancel_args).await;

    let _ = std::fs::remove_file(local);

    let mut forward_args = ssh_master_opts();
    forward_args.extend([
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-O".to_string(),
        "forward".to_string(),
        "-L".to_string(),
        forward_spec,
        target.to_string(),
    ]);
    let out = ssh(forward_args)
        .await
        .context("run ssh -O forward")
        .map_err(LinkError::Other)?;
    if !out.success() {
        return Err(LinkError::Other(anyhow!(
            "couldn't forward the Rex socket from {target}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }

    UnixStream::connect(local)
        .await
        .with_context(|| {
            format!(
                "forwarded Rex socket {} isn't reachable after ssh -O forward",
                local.display()
            )
        })
        .map_err(LinkError::Other)?;

    Ok(local.to_path_buf())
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
    use std::time::Duration;
    use tokio::net::UnixListener;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "loom-rex-link-{label}-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Default)]
    struct MockMuxState {
        forwards: HashMap<String, UnixListener>,
        calls: Vec<Vec<String>>,
        forward_calls: usize,
        cancel_calls: usize,
    }

    fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.windows(2)
            .find(|w| w[0] == flag)
            .map(|w| w[1].as_str())
    }

    #[test]
    fn reads_unix_endpoint() {
        let p = endpoint_path(br#"{"endpoint":"unix:///run/user/1000/rex/server.sock"}"#).unwrap();
        assert_eq!(p, PathBuf::from("/run/user/1000/rex/server.sock"));
        assert!(endpoint_path(br#"{"endpoint":"https://x"}"#).is_err());
    }

    #[tokio::test]
    async fn concurrent_remote_socket_calls_reuse_single_forward() {
        let dir = TempDir::new("concurrent");
        let local = dir.path().join("rex-ssh_devbox.sock");
        let state = Arc::new(std::sync::Mutex::new(MockMuxState::default()));

        let mut tasks = Vec::new();
        for _ in 0..4 {
            let local = local.clone();
            let state = state.clone();
            tasks.push(tokio::spawn(async move {
                remote_socket_with("tim@devbox", &local, move |args| {
                    let state = state.clone();
                    async move {
                        let cmd = flag_value(&args, "-O").map(str::to_string);
                        let spec = flag_value(&args, "-L").map(str::to_string);
                        if cmd.is_none() {
                            tokio::time::sleep(Duration::from_millis(30)).await;
                        }
                        let mut st = state.lock().unwrap();
                        st.calls.push(args);
                        match (cmd.as_deref(), spec) {
                            (Some("cancel"), Some(spec)) => {
                                st.cancel_calls += 1;
                                st.forwards.remove(&spec);
                                Ok(SshOutput { code: Some(0), stdout: Vec::new(), stderr: Vec::new() })
                            }
                            (Some("forward"), Some(spec)) => {
                                st.forward_calls += 1;
                                // Mimic OpenSSH ControlMaster: if this forward is already
                                // registered, succeed without rebinding the local socket.
                                let local_path = spec.split_once(':').unwrap().0.to_string();
                                st.forwards
                                    .entry(spec)
                                    .or_insert_with(|| UnixListener::bind(&local_path).unwrap());
                                Ok(SshOutput { code: Some(0), stdout: Vec::new(), stderr: Vec::new() })
                            }
                            _ => Ok(SshOutput {
                                code: Some(0),
                                stdout: br#"{"endpoint":"unix:///run/user/1000/rex/server.sock"}"#
                                    .to_vec(),
                                stderr: Vec::new(),
                            }),
                        }
                    }
                })
                .await
            }));
        }

        for task in tasks {
            let sock = task.await.unwrap().expect("remote_socket_with should succeed");
            assert_eq!(sock, local);
        }
        assert!(
            UnixStream::connect(&local).await.is_ok(),
            "forwarded socket must remain connectable after concurrent setup"
        );
        let st = state.lock().unwrap();
        assert_eq!(st.forward_calls, 1, "only the first caller should forward the socket");
        assert_eq!(st.cancel_calls, 1);
    }

    #[tokio::test]
    async fn remote_socket_recovers_from_orphaned_forward() {
        let dir = TempDir::new("orphan");
        let local = dir.path().join("rex-ssh_devbox.sock");
        let remote = "/run/user/1000/rex/server.sock";
        let spec = format!("{}:{remote}", local.display());

        // Simulate a ControlMaster still listening on an unlinked socket path.
        let orphan_listener = UnixListener::bind(&local).unwrap();
        std::fs::remove_file(&local).unwrap();
        assert!(UnixStream::connect(&local).await.is_err());

        let state = Arc::new(std::sync::Mutex::new(MockMuxState::default()));
        state
            .lock()
            .unwrap()
            .forwards
            .insert(spec.clone(), orphan_listener);

        let st_for_ssh = state.clone();
        let sock = remote_socket_with("tim@devbox", &local, move |args| {
            let state = st_for_ssh.clone();
            async move {
                let cmd = flag_value(&args, "-O").map(str::to_string);
                let spec = flag_value(&args, "-L").map(str::to_string);
                let mut st = state.lock().unwrap();
                st.calls.push(args);
                match (cmd.as_deref(), spec) {
                    (Some("cancel"), Some(spec)) => {
                        st.cancel_calls += 1;
                        st.forwards.remove(&spec);
                        Ok(SshOutput { code: Some(0), stdout: Vec::new(), stderr: Vec::new() })
                    }
                    (Some("forward"), Some(spec)) => {
                        st.forward_calls += 1;
                        let local_path = spec.split_once(':').unwrap().0.to_string();
                        st.forwards
                            .entry(spec)
                            .or_insert_with(|| UnixListener::bind(&local_path).unwrap());
                        Ok(SshOutput { code: Some(0), stdout: Vec::new(), stderr: Vec::new() })
                    }
                    _ => Ok(SshOutput {
                        code: Some(0),
                        stdout: format!(r#"{{"endpoint":"unix://{remote}"}}"#).into_bytes(),
                        stderr: Vec::new(),
                    }),
                }
            }
        })
        .await
        .expect("should cancel orphaned forward and rebind");

        assert_eq!(sock, local);
        assert!(UnixStream::connect(&local).await.is_ok());

        let st = state.lock().unwrap();
        assert_eq!(st.calls.len(), 3);
        assert_eq!(flag_value(&st.calls[1], "-O"), Some("cancel"));
        assert_eq!(flag_value(&st.calls[1], "-L"), Some(spec.as_str()));
        assert!(st.calls[1].windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
        assert_eq!(flag_value(&st.calls[2], "-O"), Some("forward"));
        assert_eq!(flag_value(&st.calls[2], "-L"), Some(spec.as_str()));
        assert!(st.calls[2].windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
    }

    #[tokio::test]
    async fn remote_socket_errors_when_forwarded_socket_unreachable() {
        let dir = TempDir::new("unreachable");
        let local = dir.path().join("rex-ssh_devbox.sock");

        let err = remote_socket_with("tim@devbox", &local, |args| async move {
            match flag_value(&args, "-O") {
                Some("cancel") | Some("forward") => Ok(SshOutput {
                    code: Some(0),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                }),
                _ => Ok(SshOutput {
                    code: Some(0),
                    stdout: br#"{"endpoint":"unix:///run/user/1000/rex/server.sock"}"#.to_vec(),
                    stderr: Vec::new(),
                }),
            }
        })
        .await
        .unwrap_err();

        assert!(
            err.to_string().contains("isn't reachable after ssh -O forward"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn remote_socket_reports_not_installed() {
        let dir = TempDir::new("not-installed");
        let local = dir.path().join("rex-ssh_devbox.sock");

        let err = remote_socket_with("tim@devbox", &local, |_args| async move {
            Ok(SshOutput {
                code: Some(127),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        })
        .await
        .unwrap_err();

        assert!(matches!(err, LinkError::NotInstalled));
    }
}
