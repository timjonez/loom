//! Launches a plain shell session through the local Rex server.
//! `cargo test -p loom-harness --test manager_live -- --ignored`

use loom_core::hosts::local_host;
use loom_core::models::{Session, SessionStatus, Workstream, WorkstreamStatus};
use loom_core::store::SqliteStore;
use loom_harness::manager::{HarnessEvent, SessionManager};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

fn setup(dir: &str) -> (SqliteStore, Session) {
    let store = SqliteStore::open_in_memory().unwrap();
    store.upsert_host(&local_host()).unwrap();
    store
        .upsert_workstream(&Workstream {
            id: "u1".into(),
            title: "Live".into(),
            ticket_id: None,
            default_host_id: "local".into(),
            default_cwd: dir.into(),
            status: WorkstreamStatus::Active,
            muted: false,
            details: String::new(),
            profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
            created_at: 0,
            updated_at: 0,
        })
        .unwrap();
    let sess = Session {
        id: "s-live-shell".into(),
        workstream_id: "u1".into(),
        host_id: "local".into(),
        title: "live shell".into(),
        status: SessionStatus::Ready,
        rex_session_id: None,
        rex_block_id: None,
        cwd: dir.into(),
        worktree_path: None,
        archived_at: None,
        agent_session: None,
        muted: false,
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
#[ignore = "needs a local Rex server"]
async fn shell_launch_reattach_stop() {
    let dir = std::env::temp_dir().join(format!("loom-live-shell-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (store, sess) = setup(dir.to_str().unwrap());
    let (mgr, mut rx) = SessionManager::headless(
        store.clone(),
        loom_harness::notify::Notifier::new(Box::new(|_| {})),
    );

    mgr.launch(&sess, &local_host()).await;
    let s = wait_for(&mgr, &store, &mut rx, &sess.id, |s| {
        s.rex_session_id.is_some() && s.status.is_running()
    })
    .await;

    let term = mgr.terminal(&sess.id).expect("terminal");
    assert!(term.is_persistent() && term.is_attached());

    // A second manager, as after Loom restarts, reattaches to the same shell.
    let (mgr2, mut rx2) = SessionManager::headless(
        store.clone(),
        loom_harness::notify::Notifier::new(Box::new(|_| {})),
    );
    mgr2.reattach(&s, &local_host()).await;
    assert!(mgr2.terminal(&sess.id).is_some());
    drop(mgr2);
    while let Ok((id, ev)) = rx2.try_recv() {
        mgr.apply_event(&id, &ev);
    }

    mgr.stop(&s, &local_host()).await;
    wait_for(&mgr, &store, &mut rx, &sess.id, |s| s.status == SessionStatus::Finished).await;
    assert!(mgr.terminal(&sess.id).is_none());
    std::fs::remove_dir_all(dir).ok();
}
