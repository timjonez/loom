use loom_core::hosts::local_host;
use loom_core::models::RemoteDevice;
use loom_core::store::SqliteStore;
use loom_harness::control::{ControlApi, ControlExtension};
use loom_harness::manager::SessionManager;
use loom_harness::notify::Notifier;
use loom_remote::{RemoteControlMethods, RemoteController, RemoteSettings};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn controller(dir: &std::path::Path) -> (Arc<RemoteController>, SqliteStore, Arc<AtomicUsize>) {
    let store = SqliteStore::open_in_memory().unwrap();
    store.upsert_host(&local_host()).unwrap();
    let (mgr, _rx) = SessionManager::with_notifier(
        store.clone(),
        egui::Context::default(),
        Notifier::new(Box::new(|_| {})),
    );
    let changes = Arc::new(AtomicUsize::new(0));
    let c = changes.clone();
    let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        c.fetch_add(1, Ordering::SeqCst);
    });
    let api = ControlApi::new(dir.join("control.sock"), Arc::new(mgr), on_change.clone());
    let ctl = RemoteController::new(api, tokio::runtime::Handle::current(), dir, on_change);
    (ctl, store, changes)
}

fn loopback() -> RemoteSettings {
    RemoteSettings {
        enabled: true,
        bind_address: Some("127.0.0.1".into()),
        port: 0,
    }
}

#[tokio::test]
async fn starts_off_and_refuses_to_pair() {
    let dir = tempfile::tempdir().unwrap();
    let (ctl, _, _) = controller(dir.path());
    let st = ctl.status();
    assert!(!st.enabled);
    assert!(!st.listening);
    assert!(ctl.begin_pairing().is_err());
}

#[tokio::test]
async fn enabling_listens_and_pairing_links_carry_the_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let (ctl, _, changes) = controller(dir.path());
    ctl.update_settings(loopback()).unwrap();
    assert!(changes.load(Ordering::SeqCst) > 0);
    assert!(dir.path().join("remote.json").exists());

    let st = ctl.status();
    assert!(st.listening, "{:?}", st.error);
    let addr = st.address.unwrap();
    assert!(addr.starts_with("127.0.0.1:"), "{addr}");
    let fp = st.fingerprint.unwrap();

    let info = ctl.begin_pairing().unwrap();
    assert!(info.uri.starts_with(&format!("loom://pair?h=127.0.0.1&p={}", &addr[10..])));
    assert!(info.uri.contains(&format!("fp={fp}")));
    assert!(info.uri.contains(&format!("c={}", info.code)));
    assert_eq!(ctl.current_pairing(), Some(info));

    ctl.set_enabled(false).unwrap();
    assert!(!ctl.status().listening);
    assert_eq!(ctl.current_pairing(), None, "turning off cancels pairing");
}

#[tokio::test]
async fn a_bad_address_reports_an_error_instead_of_listening() {
    let dir = tempfile::tempdir().unwrap();
    let (ctl, _, _) = controller(dir.path());
    ctl.update_settings(RemoteSettings {
        bind_address: Some("203.0.113.9".into()),
        ..loopback()
    })
    .unwrap();
    let st = ctl.status();
    assert!(st.enabled);
    assert!(!st.listening);
    assert!(st.error.is_some());
}

#[tokio::test]
async fn remote_methods_on_the_control_socket() {
    let dir = tempfile::tempdir().unwrap();
    let (ctl, store, _) = controller(dir.path());
    let methods = RemoteControlMethods(ctl.clone());

    assert!(methods.call("session.list", json!({})).await.is_none(), "not ours");

    let st = methods.call("remote.enable", json!({"enabled": true})).await.unwrap().unwrap();
    assert_eq!(st["enabled"], true);
    // Re-point at loopback so the test doesn't depend on this machine's network.
    ctl.update_settings(loopback()).unwrap();

    let pair = methods.call("remote.pair", json!(null)).await.unwrap().unwrap();
    assert_eq!(pair["code"].as_str().unwrap().len(), 8);

    store
        .insert_remote_device(&RemoteDevice {
            id: "d-1".into(),
            name: "Pixel".into(),
            token_hash: "h".into(),
            last_seen_at: None,
            last_ip: None,
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();
    let devices = methods.call("remote.devices", json!({})).await.unwrap().unwrap();
    assert_eq!(devices[0]["name"], "Pixel");
    assert!(devices[0].get("token_hash").is_none());

    let r = methods.call("remote.revoke", json!({"device_id": "d-1"})).await.unwrap().unwrap();
    assert_eq!(r["revoked"], true);
    assert!(methods.call("remote.revoke", json!({"device_id": "d-1"})).await.unwrap().is_err());
}
