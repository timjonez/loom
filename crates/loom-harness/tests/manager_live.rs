//! Launches real harnesses through the local Rex server.
//! `cargo test -p loom-harness --test manager_live -- --ignored`

use loom_core::hosts::local_host;
use loom_core::models::{HarnessKind, Session, SessionStatus, Unit, UnitStatus};
use loom_core::store::SqliteStore;
use loom_harness::command::DEFAULT_MODE;
use loom_harness::manager::{HarnessEvent, SessionManager};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

fn setup(harness: HarnessKind, dir: &str) -> (SqliteStore, Session) {
    let store = SqliteStore::open_in_memory().unwrap();
    store.upsert_host(&local_host()).unwrap();
    store
        .upsert_unit(&Unit {
            id: "u1".into(),
            title: "Live".into(),
            ticket_id: None,
            default_host_id: "local".into(),
            default_cwd: dir.into(),
            status: UnitStatus::Active,
            created_at: 0,
            updated_at: 0,
        })
        .unwrap();
    let sess = Session {
        id: format!("s-live-{}", harness.as_str()),
        unit_id: "u1".into(),
        host_id: "local".into(),
        title: format!("live {}", harness.as_str()),
        harness,
        model: String::new(),
        mode: DEFAULT_MODE.into(),
        status: SessionStatus::Ready,
        harness_session_id: None,
        rex_session_id: None,
        rex_block_id: None,
        cwd: dir.into(),
        worktree_path: None,
        created_at: 0,
        updated_at: 0,
    };
    store.upsert_session(&sess).unwrap();
    (store, sess)
}

async fn wait_for(
    mgr: &SessionManager,
    store: &SqliteStore,
    rx: &mut UnboundedReceiver<(String, HarnessEvent)>,
    sid: &str,
    want: impl Fn(&Session) -> bool,
) -> Session {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let s = store.get_session(sid).unwrap().unwrap();
        if want(&s) {
            return s;
        }
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some((id, ev))) => {
                if let HarnessEvent::LaunchFailed(e) = &ev {
                    panic!("launch failed: {e}");
                }
                mgr.apply_event(&id, &ev);
            }
            _ => panic!("timed out; session is {:?}", s.status),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a local Rex server and the agy CLI"]
async fn agy_launch_reattach_stop() {
    launch_reattach_stop(HarnessKind::Agy, SessionStatus::NeedsYou, "trust").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a local Rex server and the claude CLI"]
async fn claude_launch_reattach_stop() {
    launch_reattach_stop(HarnessKind::Claude, SessionStatus::NeedsYou, "trust").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a local Rex server and the opencode CLI"]
async fn opencode_launch_reattach_stop() {
    launch_reattach_stop(HarnessKind::OpenCode, SessionStatus::Idle, "ask anything").await;
}

/// Launches the harness in a fresh directory, waits for the status it
/// reports there and for `marker` on screen, reattaches as a restarted Loom
/// would, then stops it.
async fn launch_reattach_stop(harness: HarnessKind, status: SessionStatus, marker: &str) {
    let dir = std::env::temp_dir().join(format!("loom-live-{}-{}", harness.as_str(), std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (store, sess) = setup(harness, dir.to_str().unwrap());
    let (mgr, mut rx) = SessionManager::new(store.clone(), egui::Context::default());

    mgr.launch(&sess, &local_host(), None).await;
    let s = wait_for(&mgr, &store, &mut rx, &sess.id, |s| {
        s.status == status
    })
    .await;
    assert!(s.rex_session_id.is_some());

    let term = mgr.terminal(&sess.id).expect("terminal");
    assert!(term.is_persistent() && term.is_attached());
    // The repaint and output land in the emulator shortly after.
    let mut text = String::new();
    for _ in 0..50 {
        text = term.backend.lock().unwrap().text_tail(30);
        if text.to_lowercase().contains(marker) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(text.to_lowercase().contains(marker), "{text}");

    // A second manager, as after Loom restarts, reattaches to the same run.
    let (mgr2, mut rx2) = SessionManager::new(store.clone(), egui::Context::default());
    let s = store.get_session(&sess.id).unwrap().unwrap();
    mgr2.reattach(&s, &local_host()).await;
    let t2 = mgr2.terminal(&sess.id).expect("reattached");
    let mut text2 = String::new();
    for _ in 0..50 {
        text2 = t2.backend.lock().unwrap().text_tail(30);
        if text2.to_lowercase().contains(marker) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(text2.to_lowercase().contains(marker), "after reattach: {text2}");
    drop(mgr2);
    while let Ok((id, ev)) = rx2.try_recv() {
        mgr.apply_event(&id, &ev);
    }

    mgr.stop(&s, &local_host()).await;
    wait_for(&mgr, &store, &mut rx, &sess.id, |s| s.status == SessionStatus::Finished).await;
    assert!(mgr.terminal(&sess.id).is_none());
    std::fs::remove_dir_all(dir).ok();
}
