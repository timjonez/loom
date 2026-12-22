//! A Remote Control gateway for working on the phone app without the desktop
//! GUI: an in-memory store, plain PTYs, and a couple of seeded workstreams.
//!
//!     cargo run -p loom-remote --example dev_server -- [bind address, default 127.0.0.1:7520] [name, default dev-server]
//!
//! From the Android emulator, pair by hand with address `10.0.2.2:7520` and the
//! printed code. Run a second one on another port, with another name, to try
//! switching between computers.

use loom_core::hosts::local_host;
use loom_core::store::SqliteStore;
use loom_harness::control::ControlApi;
use loom_harness::manager::SessionManager;
use loom_harness::notify::Notifier;
use loom_remote::auth::{Pairing, pairing_uri};
use loom_remote::server::RemoteServer;
use loom_remote::tls::TlsIdentity;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let bind = std::env::args().nth(1).unwrap_or_else(|| "127.0.0.1:7520".into());
    let name = std::env::args().nth(2).unwrap_or_else(|| "dev-server".into());
    let store = SqliteStore::open_in_memory()?;
    let mut host = local_host();
    host.rex_enabled = false;
    store.upsert_host(&host)?;
    let (mgr, _events) =
        SessionManager::with_notifier(store.clone(), egui::Context::default(), Notifier::new(Box::new(|_| {})));
    let dir = tempfile::tempdir()?;
    let api = ControlApi::new(dir.path().join("control.sock"), Arc::new(mgr), Arc::new(|| {}));

    let cwd = std::env::current_dir()?.display().to_string();
    let call = |method: &'static str, params: Value| {
        let api = api.clone();
        async move { api.call(method, params).await }
    };
    let ws = call("workstream.create", json!({"title": "Remote Control", "cwd": cwd})).await?;
    let wid = ws["id"].as_str().unwrap_or_default().to_string();
    call("workstream.update", json!({"workstream_id": wid, "details": "Phone app and gateway"})).await?;
    let shell = call("session.create", json!({"workstream_id": wid, "title": "shell"})).await?;
    call(
        "question.ask",
        json!({
            "session_id": shell["id"],
            "prompt": "Which port should the gateway listen on by default?",
            "context": "7520 is free on most machines. 443 needs root and clashes with web servers.",
            "options": [
                {"id": "7520", "label": "7520", "description": "Unprivileged and rarely used", "recommended": true},
                {"id": "8443", "label": "8443", "description": "Common alternative HTTPS port"},
            ],
            "wait": false,
        }),
    )
    .await?;
    call(
        "session.create",
        json!({
            "workstream_id": wid,
            "title": "colors",
            "command": ["sh", "-c", "printf '\\033[1mbold\\033[0m \\033[32mgreen\\033[0m \\033[7minverse\\033[0m\\n'; exec sh"],
        }),
    )
    .await?;
    call("workstream.create", json!({"title": "Billing export", "cwd": "/tmp"})).await?;

    let identity = TlsIdentity::load_or_create(&dir.path().join("remote"))?;
    let pairing = Arc::new(Pairing::new());
    let server = RemoteServer::start(
        &tokio::runtime::Handle::current(),
        api,
        bind.parse()?,
        &identity,
        pairing.clone(),
        name.clone(),
        Arc::new(|| {}),
    )?;
    let addr = server.local_addr();
    println!("Listening on {addr}");
    println!("Certificate {}", identity.fingerprint);
    loop {
        let offer = pairing.offer();
        println!("Pairing code {} (5 minutes)", offer.code);
        println!(
            "{}",
            pairing_uri(&addr.ip().to_string(), addr.port(), &identity.fingerprint, &offer.code, &name)
        );
        tokio::time::sleep(Duration::from_secs(290)).await;
    }
}
