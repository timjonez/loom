use loom_core::control::client::ControlClient;
use loom_core::control::{
    SessionCreateParams, SessionIdParams, SessionListParams, SessionReadParams, SessionReadResult,
    SessionSendParams, SessionView, SessionWaitParams, SessionWaitResult, WorkstreamCreateParams,
    WorkstreamDetail, WorkstreamGetParams, WorkstreamListParams, WorkstreamView, WhoamiParams, WhoamiResult,
};
use loom_core::hosts::local_host;
use loom_core::models::SessionStatus;
use loom_core::store::SqliteStore;
use loom_harness::control::start_control_server;
use loom_harness::manager::{HarnessEvent, SessionManager};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn temp_socket_path(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loom-ctl-test-{}", uuid::Uuid::new_v4()));
    dir.join(format!("{label}.sock"))
}

fn setup_manager() -> Arc<SessionManager> {
    let store = SqliteStore::open_in_memory().unwrap();
    store.upsert_host(&local_host()).unwrap();
    let (mgr, _rx) = SessionManager::new(store, egui::Context::default());
    Arc::new(mgr)
}

#[tokio::test]
async fn control_server_workstream_session_crud_and_whoami() {
    let mgr = setup_manager();
    let changes = Arc::new(AtomicUsize::new(0));
    let changes_c = changes.clone();
    let sock = temp_socket_path("crud");
    let handle = start_control_server(
        sock.clone(),
        mgr.clone(),
        Arc::new(move || {
            changes_c.fetch_add(1, Ordering::SeqCst);
        }),
    )
    .unwrap();
    assert_eq!(mgr.control_socket().as_deref(), Some(sock.as_path()));

    let sock_c = sock.clone();
    tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_c).unwrap();

        let pong: Value = client.call("ping", &json!({})).unwrap();
        assert_eq!(pong["ok"], true);

        // Create workstream
        let workstream: WorkstreamView = client
            .call(
                "workstream.create",
                &WorkstreamCreateParams {
                    title: "Orchestration".into(),
                    host_id: None,
                    cwd: "/tmp".into(),
                },
            )
            .unwrap();
        assert_eq!(workstream.title, "Orchestration");
        assert_eq!(workstream.default_host_id, "local");
        assert_eq!(workstream.session_count, 0);

        let workstreams: Vec<WorkstreamView> = client
            .call("workstream.list", &WorkstreamListParams { include_archived: false })
            .unwrap();
        assert_eq!(workstreams.len(), 1);
        assert_eq!(workstreams[0].id, workstream.id);

        // Create unlaunched session so the test doesn't depend on Rex/PTY
        let sess: SessionView = client
            .call(
                "session.create",
                &SessionCreateParams {
                    workstream_id: workstream.id.clone(),
                    title: Some("Worker 1".into()),
                    host_id: None,
                    cwd: None,
                    use_worktree: false,
                    command: Vec::new(),
                    launch: false,
                },
            )
            .unwrap();
        assert_eq!(sess.title, "Worker 1");
        assert_eq!(sess.status, SessionStatus::Ready);
        assert!(!sess.attached);

        // whoami resolves the calling session and its workstream
        let me: WhoamiResult = client
            .call(
                "whoami",
                &WhoamiParams {
                    session_id: Some(sess.id.clone()),
                },
            )
            .unwrap();
        assert_eq!(me.session.as_ref().unwrap().id, sess.id);
        assert_eq!(me.workstream.as_ref().unwrap().id, workstream.id);

        // workstream.get includes sessions
        let detail: WorkstreamDetail = client
            .call("workstream.get", &WorkstreamGetParams { workstream_id: workstream.id.clone() })
            .unwrap();
        assert_eq!(detail.sessions.len(), 1);
        assert_eq!(detail.sessions[0].id, sess.id);

        // session.list filters by status
        let ready: Vec<SessionView> = client
            .call(
                "session.list",
                &SessionListParams {
                    workstream_id: None,
                    status: Some(SessionStatus::Ready),
                    include_archived: false,
                },
            )
            .unwrap();
        assert_eq!(ready.len(), 1);
        let working: Vec<SessionView> = client
            .call(
                "session.list",
                &SessionListParams {
                    workstream_id: None,
                    status: Some(SessionStatus::Working),
                    include_archived: false,
                },
            )
            .unwrap();
        assert!(working.is_empty());

        // Delete session
        let del: Value = client
            .call("session.delete", &SessionIdParams { session_id: sess.id.clone() })
            .unwrap();
        assert_eq!(del["deleted"], true);
        assert!(
            client
                .call::<_, SessionView>("session.get", &SessionIdParams { session_id: sess.id })
                .is_err()
        );
    })
    .await
    .unwrap();

    assert!(changes.load(Ordering::SeqCst) >= 3);
    drop(handle);
    assert!(!sock.exists(), "socket file should be removed on drop");
    assert!(mgr.control_socket().is_none());
}

#[tokio::test]
async fn control_server_wait_wakes_on_status_transition_and_handles_timeout() {
    let mgr = setup_manager();
    let sock = temp_socket_path("wait");
    let _handle = start_control_server(sock.clone(), mgr.clone(), Arc::new(|| {})).unwrap();

    let sock_setup = sock.clone();
    let (s1, s2) = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_setup).unwrap();
        let workstream: WorkstreamView = client
            .call(
                "workstream.create",
                &WorkstreamCreateParams {
                    title: "Wait test".into(),
                    host_id: None,
                    cwd: "/tmp".into(),
                },
            )
            .unwrap();
        let s1: SessionView = client
            .call(
                "session.create",
                &SessionCreateParams {
                    workstream_id: workstream.id.clone(),
                    title: Some("W1".into()),
                    host_id: None,
                    cwd: None,
                    use_worktree: false,
                    command: Vec::new(),
                    launch: false,
                },
            )
            .unwrap();
        let s2: SessionView = client
            .call(
                "session.create",
                &SessionCreateParams {
                    workstream_id: workstream.id,
                    title: Some("W2".into()),
                    host_id: None,
                    cwd: None,
                    use_worktree: false,
                    command: Vec::new(),
                    launch: false,
                },
            )
            .unwrap();
        (s1.id, s2.id)
    })
    .await
    .unwrap();

    // Put both sessions into Working.
    mgr.apply_event(&s1, &HarnessEvent::Launched);
    mgr.apply_event(&s2, &HarnessEvent::Launched);

    // 1. Timeout when nothing changes.
    let sock_to = sock.clone();
    let s1_c = s1.clone();
    let timed_out = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_to).unwrap();
        client
            .call::<_, SessionWaitResult>(
                "session.wait",
                &SessionWaitParams {
                    session_ids: vec![s1_c],
                    statuses: vec![SessionStatus::Idle],
                    any: false,
                    timeout_ms: Some(80),
                    include_lines: None,
                },
            )
            .unwrap()
    })
    .await
    .unwrap();
    assert!(timed_out.timed_out);

    // 2. Wake up via `--any` when s2 transitions to NeedsYou.
    let sock_any = sock.clone();
    let (s1_a, s2_a) = (s1.clone(), s2.clone());
    let wait_task = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_any).unwrap();
        client
            .call::<_, SessionWaitResult>(
                "session.wait",
                &SessionWaitParams {
                    session_ids: vec![s1_a, s2_a],
                    statuses: Vec::new(), // defaults: idle, needs_you, finished, failed
                    any: true,
                    timeout_ms: Some(5000),
                    include_lines: None,
                },
            )
            .unwrap()
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    // Simulate a live event broadcast + store update via `stop` on s2 (exits with 0 -> Finished).
    let sess2 = mgr.store().get_session(&s2).unwrap().unwrap();
    mgr.stop(&sess2, &local_host()).await;

    let res = wait_task.await.unwrap();
    assert!(!res.timed_out);
    assert_eq!(res.sessions.len(), 1);
    assert_eq!(res.sessions[0].session.id, s2);
    assert_eq!(res.sessions[0].session.status, SessionStatus::Finished);
}

#[tokio::test(flavor = "multi_thread")]
async fn control_server_send_and_read_on_live_session() {
    let mgr = setup_manager();
    let sock = temp_socket_path("live-io");
    let _handle = start_control_server(sock.clone(), mgr.clone(), Arc::new(|| {})).unwrap();

    let sock_c = sock.clone();
    let out = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_c).unwrap();
        let workstream: WorkstreamView = client
            .call(
                "workstream.create",
                &WorkstreamCreateParams {
                    title: "IO test".into(),
                    host_id: None,
                    cwd: "/tmp".into(),
                },
            )
            .unwrap();
        let sess: SessionView = client
            .call(
                "session.create",
                &SessionCreateParams {
                    workstream_id: workstream.id,
                    title: Some("Echo".into()),
                    host_id: None,
                    cwd: Some("/tmp".into()),
                    use_worktree: false,
                    command: vec!["/bin/sh".into()],
                    launch: true,
                },
            )
            .unwrap();
        assert!(sess.attached);

        let expected = format!("LOOM_ORCH_OK_{}", sess.id);
        let mut found = String::new();
        for attempt in 0..40 {
            if attempt % 5 == 0 {
                let _: Value = client
                    .call(
                        "session.send",
                        &SessionSendParams {
                            session_id: sess.id.clone(),
                            data: "echo LOOM_ORCH_OK_$LOOM_SESSION_ID".into(),
                            enter: true,
                        },
                    )
                    .unwrap();
            }
            std::thread::sleep(Duration::from_millis(50));
            let read: SessionReadResult = client
                .call(
                    "session.read",
                    &SessionReadParams {
                        session_id: sess.id.clone(),
                        lines: Some(40),
                    },
                )
                .unwrap();
            if read.text.contains(&expected) {
                found = read.text;
                break;
            }
        }

        let stopped: SessionView = client
            .call("session.stop", &SessionIdParams { session_id: sess.id.clone() })
            .unwrap();
        assert_eq!(stopped.status, SessionStatus::Finished);
        (found, expected)
    })
    .await
    .unwrap();

    assert!(
        out.0.contains(&out.1),
        "expected terminal output to contain {:?}, got:\n{}",
        out.1,
        out.0
    );
}
