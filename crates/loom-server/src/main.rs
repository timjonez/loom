//! `loomd` — headless Loom server daemon.

use anyhow::{Result, bail};
use loom_server::{LoomServer, ServerConfig};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = r#"loomd — headless Loom server daemon

USAGE:
  loomd [OPTIONS]

OPTIONS:
  --socket <path>      Unix control socket path (default: $LOOM_CONTROL_SOCK or $XDG_RUNTIME_DIR/loom/control.sock)
  --db <path>          SQLite database path (default: ~/.local/share/loom/loom.db)
  --config-dir <path>  Config directory for remote.json / trackers.json (default: ~/.config/loom)
  --no-notify          Disable headless notify-send notifications
  -V, --version        Print version and exit
  -h, --help           Print this help message
"#;

fn parse_args(args: Vec<String>) -> Result<Option<ServerConfig>> {
    let mut cfg = ServerConfig::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("loomd {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--socket" => {
                let val = it.next().ok_or_else(|| anyhow::anyhow!("--socket requires a path"))?;
                cfg.socket_path = PathBuf::from(val);
            }
            "--db" => {
                let val = it.next().ok_or_else(|| anyhow::anyhow!("--db requires a path"))?;
                cfg.db_path = PathBuf::from(val);
            }
            "--config-dir" => {
                let val = it
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--config-dir requires a path"))?;
                cfg.config_dir = PathBuf::from(val);
            }
            "--no-notify" => {
                cfg.enable_notifications = false;
            }
            other => bail!("unknown option: {other}\n\n{USAGE}"),
        }
    }
    Ok(Some(cfg))
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt::init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<()> {
    let Some(cfg) = parse_args(std::env::args().skip(1).collect())? else {
        return Ok(());
    };
    let server = LoomServer::start(cfg).await?;
    let server_id = server.server_id()?;
    tracing::info!(
        "loomd {} listening on {} (server_id={})",
        env!("CARGO_PKG_VERSION"),
        server.socket_path().display(),
        server_id
    );
    wait_for_shutdown().await;
    tracing::info!("loomd shutting down");
    drop(server);
    Ok(())
}

async fn wait_for_shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(s) = sigterm.as_mut() {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
