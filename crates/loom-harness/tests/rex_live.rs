//! Runs against the local Rex server. `cargo test -p loom-harness -- --ignored`

use loom_core::hosts::local_host;
use loom_core::models::SessionStatus;
use loom_harness::command::ShellSpec;
use loom_harness::rex::{self, RexEvent};
use std::time::Duration;
use tokio::sync::mpsc;

#[tokio::test]
#[ignore = "needs a local Rex server"]
async fn create_attach_type_and_destroy() {
    let sock = rex::link::server_socket(&local_host()).await.expect("rex server");
    let script = r#"printf '\033]7501;state=idle:app=test\007'; echo "ready $LOOM_SESSION_ID"; read line; printf '\033]7501;state=working\007got %s\n' "$line"; sleep 0.3; exit 3"#;
    let cmd = ShellSpec {
        argv: vec!["sh".into(), "-c".into(), script.into()],
        cwd: "/tmp".into(),
        env: vec![("LOOM_SESSION_ID".into(), "s-test".into())],
    };
    let target = rex::create_session(&sock, "loom test", &cmd, (100, 30)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let att = rex::attach(sock.clone(), target.clone(), tx).await.unwrap();

    let mut screen = String::new();
    let mut statuses = Vec::new();
    let mut apps = Vec::new();
    let mut foregrounds = Vec::new();
    let mut exit = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut typed = false;
    while exit.is_none() {
        let ev = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out; screen {screen:?} statuses {statuses:?}"))
            .expect("events closed");
        match ev {
            RexEvent::Repaint { content, .. } => screen.push_str(&content),
            RexEvent::Output(b) => screen.push_str(&String::from_utf8_lossy(&b)),
            RexEvent::Status(s) => statuses.push(s),
            RexEvent::App(a) => apps.push(a),
            RexEvent::Foreground(f) => foregrounds.push(f),
            RexEvent::Exited(c) => exit = Some(c),
            RexEvent::Closed(r) => panic!("closed early: {r}; screen: {screen:?}"),
            RexEvent::Disconnected(r) => panic!("disconnected early: {r}; screen: {screen:?}"),
        }
        if !typed && screen.contains("ready s-test") {
            att.io.write(b"hello\r".to_vec());
            typed = true;
        }
    }
    assert!(screen.contains("got hello"), "{screen:?}");
    assert_eq!(statuses.first(), Some(&SessionStatus::Idle), "{statuses:?}");
    assert!(statuses.contains(&SessionStatus::Working), "{statuses:?}");
    assert_eq!(exit, Some(3));
    assert_eq!(apps.first(), Some(&Some("test".to_string())), "{apps:?}");
    assert!(apps.contains(&None), "the app-less report clears it: {apps:?}");
    assert_eq!(
        foregrounds.first(),
        Some(&Some("sh".to_string())),
        "Rex reports the foreground process name: {foregrounds:?}"
    );

    assert!(rex::session_exists(&sock, &target.session_id).await.unwrap());
    rex::destroy_session(&sock, &target.session_id).await.unwrap();
    assert!(!rex::session_exists(&sock, &target.session_id).await.unwrap());
}
