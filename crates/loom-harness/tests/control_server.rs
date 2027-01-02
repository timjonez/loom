use loom_core::control::client::ControlClient;
use loom_core::control::{
    SessionCreateParams, SessionIdParams, SessionListParams, SessionReadParams, SessionReadResult,
    SessionSendParams, SessionUpdateParams, SessionView, SessionWaitParams, SessionWaitResult,
    WorkstreamArchiveParams, WorkstreamArchiveResult, WorkstreamCreateParams, WorkstreamDetail,
    WorkstreamGetParams, WorkstreamLinkParams, WorkstreamListParams, WorkstreamTicketParams,
    WorkstreamUnlinkParams, WorkstreamUpdateParams, WorkstreamView, WhoamiParams, WhoamiResult,
};
use loom_core::hosts::local_host;
use loom_core::models::{SessionStatus, WorkstreamLinkKind, WorkstreamStatus};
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
    let (mgr, _rx) = SessionManager::headless(
        store,
        loom_harness::notify::Notifier::new(Box::new(|_| {})),
    );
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
                    details: Some("  Coordinate the agents.\n".into()),
                    profile_id: None,
                },
            )
            .unwrap();
        assert_eq!(workstream.title, "Orchestration");
        assert_eq!(workstream.details, "Coordinate the agents.");
        assert_eq!(workstream.default_host_id, "local");
        assert_eq!(workstream.session_count, 0);

        let workstreams: Vec<WorkstreamView> = client
            .call("workstream.list", &WorkstreamListParams { include_archived: false, profile_id: None })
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
        // Archive hides the session; restore brings it back.
        let archived: SessionView = client
            .call("session.archive", &SessionIdParams { session_id: sess.id.clone() })
            .unwrap();
        assert!(archived.archived_at.is_some());
        let restored: SessionView = client
            .call("session.restore", &SessionIdParams { session_id: sess.id.clone() })
            .unwrap();
        assert_eq!(restored.archived_at, None);
        assert_eq!(restored.status, SessionStatus::Ready, "restoring doesn't launch unless asked");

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

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn unlaunched(workstream_id: &str, title: &str, use_worktree: bool) -> SessionCreateParams {
    SessionCreateParams {
        workstream_id: workstream_id.into(),
        title: Some(title.into()),
        host_id: None,
        cwd: None,
        use_worktree,
        command: Vec::new(),
        launch: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn control_server_edits_links_archives_and_deletes_workstreams() {
    let mgr = setup_manager();
    let store = mgr.store().clone();
    store
        .upsert_ticket(&loom_core::models::Ticket {
            id: "linear:1".into(),
            provider: "linear".into(),
            external_id: Some("1".into()),
            external_key: "ENG-1".into(),
            title: "Ticket".into(),
            description: String::new(),
            status: "Todo".into(),
            project: None,
            priority: None,
            assignee: None,
            labels: Vec::new(),
            url: None,
            updated_at: 1,
            profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
        })
        .unwrap();
    let repo = std::env::temp_dir().join(format!("loom-ctl-repo-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let repo_s = repo.to_string_lossy().into_owned();

    let sock = temp_socket_path("manage");
    let _handle = start_control_server(sock.clone(), mgr.clone(), Arc::new(|| {})).unwrap();
    tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock).unwrap();
        let create = |client: &mut ControlClient, title: &str| -> WorkstreamView {
            client
                .call(
                    "workstream.create",
                    &WorkstreamCreateParams { title: title.into(), host_id: None, cwd: repo_s.clone(), details: None, profile_id: None },
                )
                .unwrap()
        };
        let a = create(&mut client, "A");
        let b = create(&mut client, "B");

        // Update only what's given; mute rides along.
        let a2: WorkstreamView = client
            .call(
                "workstream.update",
                &WorkstreamUpdateParams {
                    workstream_id: a.id.clone(),
                    title: Some("  Renamed  ".into()),
                    muted: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(a2.title, "Renamed");
        assert_eq!(a2.default_cwd, a.default_cwd);
        assert!(a2.muted);
        assert!(a2.details.is_empty());
        let set_details = |details: &str| WorkstreamUpdateParams {
            workstream_id: a.id.clone(),
            details: Some(details.into()),
            ..Default::default()
        };
        let d: WorkstreamView = client.call("workstream.update", &set_details(" Why and how ")).unwrap();
        assert_eq!((d.title.as_str(), d.details.as_str()), ("Renamed", "Why and how"));
        let d: WorkstreamView = client.call("workstream.update", &set_details("")).unwrap();
        assert!(d.details.is_empty(), "an empty string clears the details");
        let empty = WorkstreamUpdateParams {
            workstream_id: a.id.clone(),
            title: Some(" ".into()),
            ..Default::default()
        };
        assert!(client.call::<_, WorkstreamView>("workstream.update", &empty).is_err());
        let bad_host = WorkstreamUpdateParams {
            workstream_id: a.id.clone(),
            host_id: Some("ssh:nope".into()),
            ..Default::default()
        };
        assert!(client.call::<_, WorkstreamView>("workstream.update", &bad_host).is_err());

        // Tickets attach by key and detach.
        let attach = |ticket: Option<&str>| WorkstreamTicketParams {
            workstream_id: a.id.clone(),
            ticket: ticket.map(Into::into),
        };
        let t: WorkstreamView = client.call("workstream.set_ticket", &attach(Some("eng-1"))).unwrap();
        assert_eq!(t.ticket_id.as_deref(), Some("linear:1"));
        assert!(client.call::<_, WorkstreamView>("workstream.set_ticket", &attach(Some("ENG-404"))).is_err());
        let t: WorkstreamView = client.call("workstream.set_ticket", &attach(None)).unwrap();
        assert_eq!(t.ticket_id, None);

        // Links, then unlink from the other side.
        let _: Value = client
            .call(
                "workstream.link",
                &WorkstreamLinkParams {
                    from_workstream_id: a.id.clone(),
                    to_workstream_id: b.id.clone(),
                    kind: WorkstreamLinkKind::Blocks,
                },
            )
            .unwrap();
        assert_eq!(store.list_workstream_links().unwrap().len(), 1);
        let _: Value = client
            .call(
                "workstream.unlink",
                &WorkstreamUnlinkParams { workstream_id: b.id.clone(), other_workstream_id: a.id.clone() },
            )
            .unwrap();
        assert!(store.list_workstream_links().unwrap().is_empty());

        // Sessions rename and mute.
        let s: SessionView = client.call("session.create", &unlaunched(&a.id, "S", false)).unwrap();
        let s: SessionView = client
            .call(
                "session.update",
                &SessionUpdateParams { session_id: s.id, title: Some("Tests".into()), muted: Some(true) },
            )
            .unwrap();
        assert_eq!(s.title, "Tests");
        assert!(s.muted);

        // Archive removes clean worktrees and keeps dirty ones.
        let clean: SessionView = client.call("session.create", &unlaunched(&a.id, "clean", true)).unwrap();
        let dirty: SessionView = client.call("session.create", &unlaunched(&a.id, "dirty", true)).unwrap();
        let clean_wt = clean.worktree_path.clone().unwrap();
        let dirty_wt = dirty.worktree_path.clone().unwrap();
        std::fs::write(std::path::Path::new(&dirty_wt).join("wip.txt"), "wip").unwrap();
        let res: WorkstreamArchiveResult = client
            .call(
                "workstream.archive",
                &WorkstreamArchiveParams { workstream_id: a.id.clone(), keep_worktrees: false, force_worktrees: false },
            )
            .unwrap();
        assert_eq!(res.workstream.status, WorkstreamStatus::Archived);
        assert_eq!(res.removed_worktrees, vec![clean_wt.clone()]);
        assert_eq!(res.kept_worktrees.len(), 1);
        assert!(res.kept_worktrees[0].contains("uncommitted"), "{:?}", res.kept_worktrees);
        assert!(!std::path::Path::new(&clean_wt).exists());
        assert!(std::path::Path::new(&dirty_wt).exists());
        assert_eq!(store.get_session(&clean.id).unwrap().unwrap().worktree_path, None);

        let back: WorkstreamView = client
            .call("workstream.unarchive", &WorkstreamGetParams { workstream_id: a.id.clone() })
            .unwrap();
        assert_eq!(back.status, WorkstreamStatus::Active);

        // Delete reports what it left on disk.
        let del: Value = client
            .call("workstream.delete", &WorkstreamGetParams { workstream_id: a.id.clone() })
            .unwrap();
        assert_eq!(del["deleted"], true);
        assert_eq!(del["worktrees_left_on_disk"], json!([dirty_wt]));
        assert!(store.get_workstream(&a.id).unwrap().is_none());
        assert!(store.list_sessions(Some(&a.id)).unwrap().is_empty());
        assert!(store.get_workstream(&b.id).unwrap().is_some());
    })
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(repo);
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
                    details: None,
                    profile_id: None,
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
    mgr.apply_event(&s1, &HarnessEvent::Launched { at_prompt: false });
    mgr.apply_event(&s2, &HarnessEvent::Launched { at_prompt: false });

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
                    details: None,
                    profile_id: None,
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

#[tokio::test(flavor = "multi_thread")]
async fn control_server_question_ask_blocks_until_answered_or_dismissed() {
    use loom_core::control::{
        QuestionAnswerParams, QuestionAskParams, QuestionAskResult, QuestionIdParams,
        QuestionListParams, QuestionOptionInput,
    };
    use loom_core::models::{Question, QuestionStatus};

    let mgr = setup_manager();
    let sock = temp_socket_path("questions");
    let _handle = start_control_server(sock.clone(), mgr.clone(), Arc::new(|| {})).unwrap();

    // Seed a workstream + session.
    let sock_setup = sock.clone();
    let sess_id = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_setup).unwrap();
        let ws: WorkstreamView = client
            .call(
                "workstream.create",
                &WorkstreamCreateParams {
                    title: "Question WS".into(),
                    host_id: None,
                    cwd: "/tmp".into(),
                    details: None,
                    profile_id: None,
                },
            )
            .unwrap();
        let s: SessionView = client
            .call(
                "session.create",
                &SessionCreateParams {
                    workstream_id: ws.id,
                    title: Some("Agent".into()),
                    host_id: None,
                    cwd: Some("/tmp".into()),
                    use_worktree: false,
                    command: Vec::new(),
                    launch: false,
                },
            )
            .unwrap();
        s.id
    })
    .await
    .unwrap();

    // 1. Blocking ask -> answered by another client.
    let sock_ask = sock.clone();
    let sid_ask = sess_id.clone();
    let ask_task = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_ask).unwrap();
        let res: QuestionAskResult = client
            .call(
                "question.ask",
                &QuestionAskParams {
                    session_id: Some(sid_ask),
                    prompt: "Which storage backend?".into(),
                    context: "Need fast local queries.".into(),
                    options: vec![
                        QuestionOptionInput {
                            id: Some("sqlite".into()),
                            label: "SQLite".into(),
                            description: "Embedded".into(),
                            recommended: true,
                        },
                        QuestionOptionInput {
                            id: Some("pg".into()),
                            label: "Postgres".into(),
                            description: "External server".into(),
                            recommended: false,
                        },
                    ],
                    multi_select: false,
                    allow_custom: true,
                    wait: true,
                    timeout_ms: Some(5000),
                },
            )
            .unwrap();
        res
    });

    // Wait until the question appears as pending, then answer it.
    let sock_ans = sock.clone();
    let answered_qid = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_ans).unwrap();
        let mut qid = None;
        for _ in 0..40 {
            let pending: Vec<Question> = client
                .call(
                    "question.list",
                    &QuestionListParams {
                        status: Some(QuestionStatus::Pending),
                        session_id: None,
                    },
                )
                .unwrap();
            if let Some(q) = pending.first() {
                qid = Some(q.id.clone());
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let qid = qid.expect("pending question should appear");
        let _: Question = client
            .call(
                "question.answer",
                &QuestionAnswerParams {
                    question_id: qid.clone(),
                    selected_ids: vec!["sqlite".into()],
                    custom_text: Some("with WAL mode".into()),
                },
            )
            .unwrap();
        qid
    })
    .await
    .unwrap();

    let ask_res = ask_task.await.unwrap();
    assert!(!ask_res.timed_out);
    assert_eq!(ask_res.question.id, answered_qid);
    assert_eq!(ask_res.question.status, QuestionStatus::Answered);
    let ans = ask_res.question.answer.unwrap();
    assert_eq!(ans.selected_ids, vec!["sqlite"]);
    assert_eq!(ans.selected_labels, vec!["SQLite"]);
    assert_eq!(ans.custom_text.as_deref(), Some("with WAL mode"));

    // 2. Blocking ask -> dismissed.
    let sock_d1 = sock.clone();
    let sid_d = sess_id.clone();
    let dismiss_task = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_d1).unwrap();
        let res: QuestionAskResult = client
            .call(
                "question.ask",
                &QuestionAskParams {
                    session_id: Some(sid_d),
                    prompt: "Proceed with refactor?".into(),
                    context: String::new(),
                    options: Vec::new(),
                    multi_select: false,
                    allow_custom: true,
                    wait: true,
                    timeout_ms: Some(5000),
                },
            )
            .unwrap();
        res
    });

    let sock_d2 = sock.clone();
    tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_d2).unwrap();
        for _ in 0..40 {
            let pending: Vec<Question> = client
                .call(
                    "question.list",
                    &QuestionListParams {
                        status: Some(QuestionStatus::Pending),
                        session_id: None,
                    },
                )
                .unwrap();
            if let Some(q) = pending.first() {
                let _: Question = client
                    .call("question.dismiss", &QuestionIdParams { question_id: q.id.clone() })
                    .unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("pending question never appeared");
    })
    .await
    .unwrap();

    let dismiss_res = dismiss_task.await.unwrap();
    assert!(!dismiss_res.timed_out);
    assert_eq!(dismiss_res.question.status, QuestionStatus::Dismissed);

    // 3. Blocking ask -> timeout.
    let sock_t = sock.clone();
    let timeout_res = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_t).unwrap();
        let res: QuestionAskResult = client
            .call(
                "question.ask",
                &QuestionAskParams {
                    session_id: Some(sess_id),
                    prompt: "Will timeout".into(),
                    context: String::new(),
                    options: Vec::new(),
                    multi_select: false,
                    allow_custom: true,
                    wait: true,
                    timeout_ms: Some(60),
                },
            )
            .unwrap();
        res
    })
    .await
    .unwrap();
    assert!(timeout_res.timed_out);
    assert_eq!(timeout_res.question.status, QuestionStatus::Expired);
}

#[tokio::test]
async fn control_api_input_screen_and_extensions() {
    use loom_harness::control::{ControlApi, ControlExtension, serve_control_socket};

    struct Echo;
    #[async_trait::async_trait]
    impl ControlExtension for Echo {
        async fn call(&self, method: &str, params: Value) -> Option<anyhow::Result<Value>> {
            (method == "test.echo").then(|| Ok(params))
        }
    }

    let mgr = setup_manager();
    let sock = temp_socket_path("api");
    let api = ControlApi::new(sock.clone(), mgr.clone(), Arc::new(|| {}));
    api.set_extension(Some(Arc::new(Echo)));
    let _handle = serve_control_socket(api.clone()).unwrap();

    // The same methods answer in-process, as Remote Control calls them.
    let ws: WorkstreamView = serde_json::from_value(
        api.call("workstream.create", json!({"title": "Direct", "cwd": "/tmp"}))
            .await
            .unwrap(),
    )
    .unwrap();
    let sess: SessionView = serde_json::from_value(
        api.call(
            "session.create",
            json!({"workstream_id": ws.id, "launch": false}),
        )
        .await
        .unwrap(),
    )
    .unwrap();

    tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock).unwrap();
        let echo: Value = client.call("test.echo", &json!({"x": 1})).unwrap();
        assert_eq!(echo, json!({"x": 1}));

        let err = client
            .call::<_, Value>("session.input", &json!({"session_id": sess.id, "data": "\u{1b}"}))
            .unwrap_err();
        assert!(format!("{err:#}").contains("no live terminal"), "{err:#}");
        let err = client
            .call::<_, Value>("session.screen", &json!({"session_id": sess.id}))
            .unwrap_err();
        assert!(format!("{err:#}").contains("no live terminal"), "{err:#}");
        assert!(
            client
                .call::<_, Value>("session.screen", &json!({"session_id": "s-nope"}))
                .is_err()
        );
    })
    .await
    .unwrap();
}
