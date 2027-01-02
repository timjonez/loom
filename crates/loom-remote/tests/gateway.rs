//! Drives the Remote Control gateway the way the Android app does: a TLS
//! WebSocket with the certificate pinned by fingerprint.

use futures_util::{SinkExt, StreamExt};
use loom_core::hosts::local_host;
use loom_core::models::{Question, QuestionStatus, Session, SessionStatus, Workstream, WorkstreamStatus};
use loom_core::store::SqliteStore;
use loom_harness::control::ControlApi;
use loom_harness::manager::SessionManager;
use loom_harness::notify::Notifier;
use loom_remote::auth::Pairing;
use loom_remote::server::RemoteServer;
use loom_remote::tls::{TlsIdentity, fingerprint};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{self, DigitallySignedStruct, SignatureScheme};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

type Client = WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;

#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Accepts exactly one certificate, by SHA-256 fingerprint.
#[derive(Debug)]
struct Pinned(String);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if fingerprint(end_entity) == self.0 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("certificate fingerprint mismatch".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &provider().signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &provider().signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider().signature_verification_algorithms.supported_schemes()
    }
}

struct Fixture {
    server: RemoteServer,
    pairing: Arc<Pairing>,
    fingerprint: String,
    store: SqliteStore,
    _dir: tempfile::TempDir,
}

fn start() -> Fixture {
    let store = SqliteStore::open_in_memory().unwrap();
    store.upsert_host(&local_host()).unwrap();
    let (mgr, _rx) = SessionManager::headless(store.clone(), Notifier::new(Box::new(|_| {})));
    let dir = tempfile::tempdir().unwrap();
    let api = ControlApi::new(dir.path().join("control.sock"), Arc::new(mgr), Arc::new(|| {}));
    let identity = TlsIdentity::load_or_create(&dir.path().join("remote")).unwrap();
    let pairing = Arc::new(Pairing::new());
    let server = RemoteServer::start(
        &tokio::runtime::Handle::current(),
        api,
        "127.0.0.1:0".parse().unwrap(),
        &identity,
        pairing.clone(),
        "test-box".into(),
        Arc::new(|| {}),
    )
    .unwrap();
    Fixture {
        server,
        pairing,
        fingerprint: identity.fingerprint,
        store,
        _dir: dir,
    }
}

async fn connect(addr: SocketAddr, pin: &str) -> anyhow::Result<Client> {
    let cfg = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned(pin.to_string())))
        .with_no_client_auth();
    let tcp = TcpStream::connect(addr).await?;
    let tls = TlsConnector::from(Arc::new(cfg))
        .connect(ServerName::try_from("loom.remote")?, tcp)
        .await?;
    let (ws, _) = tokio_tungstenite::client_async("wss://loom.remote/", tls).await?;
    Ok(ws)
}

async fn send(ws: &mut Client, id: u64, method: &str, params: Value) {
    let req = json!({"id": id, "method": method, "params": params});
    ws.send(Message::text(req.to_string())).await.unwrap();
}

/// The next JSON message, skipping pings. `None` when the socket closed.
async fn next(ws: &mut Client) -> Option<Value> {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out waiting for a message")?;
        match msg {
            Ok(Message::Text(t)) => return Some(serde_json::from_str(&t).unwrap()),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => continue,
        }
    }
}

/// The response to request `id`, skipping events.
async fn response(ws: &mut Client, id: u64) -> Value {
    loop {
        let v = next(ws).await.expect("socket closed before the response");
        if v.get("id").and_then(Value::as_u64) == Some(id) && v.get("ok").is_some() {
            return v;
        }
    }
}

async fn call(ws: &mut Client, id: u64, method: &str, params: Value) -> Value {
    send(ws, id, method, params).await;
    response(ws, id).await
}

async fn pair(f: &Fixture) -> (Client, String, String) {
    let code = f.pairing.offer().code;
    let mut ws = connect(f.server.local_addr(), &f.fingerprint).await.unwrap();
    let r = call(&mut ws, 1, "pair", json!({"code": code, "device_name": "Pixel 9"})).await;
    assert_eq!(r["ok"], true, "{r}");
    let token = r["result"]["token"].as_str().unwrap().to_string();
    let device_id = r["result"]["device_id"].as_str().unwrap().to_string();
    assert_eq!(r["result"]["server_name"], "test-box");
    assert_eq!(r["result"]["protocol"], 2);
    (ws, token, device_id)
}

#[tokio::test]
async fn pairing_then_signing_in_with_the_token() {
    let f = start();
    let (mut ws, token, device_id) = pair(&f).await;

    // The paired connection is signed in already.
    let r = call(&mut ws, 2, "workstream.list", json!({})).await;
    assert_eq!(r["ok"], true, "{r}");

    let devices = f.store.list_remote_devices().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, device_id);
    assert_eq!(devices[0].name, "Pixel 9");
    assert_ne!(devices[0].token_hash, token, "only a hash is stored");
    assert_eq!(f.server.connections().len(), 1);

    let mut again = connect(f.server.local_addr(), &f.fingerprint).await.unwrap();
    let r = call(&mut again, 1, "hello", json!({"token": token, "protocol": 1})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["device_id"], device_id);
    assert!(r["result"].get("token").is_none());
    let r = call(
        &mut again,
        2,
        "workstream.create",
        json!({"title": "From the phone", "cwd": "/tmp"}),
    )
    .await;
    assert_eq!(r["result"]["title"], "From the phone");
}

#[tokio::test]
async fn pairing_codes_work_once() {
    let f = start();
    let code = f.pairing.offer().code;
    let mut a = connect(f.server.local_addr(), &f.fingerprint).await.unwrap();
    let r = call(&mut a, 1, "pair", json!({"code": code, "device_name": "A"})).await;
    assert_eq!(r["ok"], true);

    let mut b = connect(f.server.local_addr(), &f.fingerprint).await.unwrap();
    let r = call(&mut b, 1, "pair", json!({"code": code, "device_name": "B"})).await;
    assert_eq!(r["ok"], false);
    assert!(next(&mut b).await.is_none(), "a failed pairing closes the socket");
}

#[tokio::test]
async fn everything_needs_sign_in_first() {
    let f = start();
    let mut ws = connect(f.server.local_addr(), &f.fingerprint).await.unwrap();
    let r = call(&mut ws, 1, "workstream.list", json!({})).await;
    assert_eq!(r["ok"], false);
    assert!(next(&mut ws).await.is_none());

    let mut ws = connect(f.server.local_addr(), &f.fingerprint).await.unwrap();
    let r = call(&mut ws, 1, "hello", json!({"token": "made-up"})).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("Pair again"));
}

#[tokio::test]
async fn a_wrong_certificate_is_refused_by_the_client() {
    let f = start();
    assert!(connect(f.server.local_addr(), &"0".repeat(64)).await.is_err());
}

#[tokio::test]
async fn management_methods_are_blocked_remotely() {
    let f = start();
    let (mut ws, _, _) = pair(&f).await;
    for (id, m) in [(2, "remote.pair"), (3, "remote.status"), (4, "question.ask")] {
        let r = call(&mut ws, id, m, json!({})).await;
        assert_eq!(r["ok"], false, "{m}");
        assert!(r["error"].as_str().unwrap().contains("isn't available"), "{r}");
    }
}

#[tokio::test]
async fn revoking_a_device_disconnects_it_and_its_token_stops_working() {
    let f = start();
    let (mut ws, token, device_id) = pair(&f).await;
    assert!(f.store.delete_remote_device(&device_id).unwrap());
    f.server.disconnect_device(&device_id);
    assert!(next(&mut ws).await.is_none(), "the connection closes");

    let mut ws = connect(f.server.local_addr(), &f.fingerprint).await.unwrap();
    let r = call(&mut ws, 1, "hello", json!({"token": token})).await;
    assert_eq!(r["ok"], false);
}

#[tokio::test]
async fn repeated_failures_lock_out_the_address() {
    let f = start();
    for _ in 0..loom_remote::auth::MAX_FAILURES_PER_WINDOW {
        let mut ws = connect(f.server.local_addr(), &f.fingerprint).await.unwrap();
        let r = call(&mut ws, 1, "hello", json!({"token": "nope"})).await;
        assert_eq!(r["ok"], false);
    }
    assert!(
        connect(f.server.local_addr(), &f.fingerprint).await.is_err(),
        "the address is refused before TLS"
    );
}

#[tokio::test]
async fn changes_and_new_questions_are_pushed() {
    let f = start();
    let (mut ws, _, _) = pair(&f).await;

    let now = chrono::Utc::now().timestamp();
    f.store
        .upsert_workstream(&Workstream {
            id: "w-1".into(),
            title: "Auth".into(),
            ticket_id: None,
            default_host_id: "local".into(),
            default_cwd: "/tmp".into(),
            status: WorkstreamStatus::Active,
            muted: false,
            details: String::new(),
            profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
            created_at: now,
            updated_at: now,
        })
        .unwrap();
    f.store
        .upsert_session(&Session {
            id: "s-1".into(),
            workstream_id: "w-1".into(),
            host_id: "local".into(),
            title: "Worker".into(),
            status: SessionStatus::Working,
            rex_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            archived_at: None,
            muted: false,
            agent_session: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
    // Let the poller see the first state, then add a question.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    f.store
        .insert_question(&Question {
            id: "q-1".into(),
            session_id: "s-1".into(),
            workstream_id: "w-1".into(),
            prompt: "Which auth?".into(),
            context: String::new(),
            options: Vec::new(),
            multi_select: false,
            allow_custom: true,
            status: QuestionStatus::Pending,
            answer: None,
            created_at: now,
            answered_at: None,
        })
        .unwrap();

    let mut saw_question = false;
    let mut saw_change = false;
    while !(saw_question && saw_change) {
        let v = next(&mut ws).await.expect("socket closed");
        match v["event"].as_str() {
            Some("question.created") => {
                assert_eq!(v["data"]["question"]["prompt"], "Which auth?");
                assert_eq!(v["data"]["session_title"], "Worker");
                assert_eq!(v["data"]["workstream_title"], "Auth");
                saw_question = true;
            }
            Some("state.changed") => saw_change = true,
            _ => {}
        }
    }
}

#[tokio::test]
async fn terminal_subscribe_needs_a_live_terminal() {
    let f = start();
    let (mut ws, _, _) = pair(&f).await;
    let r = call(&mut ws, 2, "terminal.subscribe", json!({"session_id": "s-missing"})).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("no live terminal"), "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn streams_a_live_terminal_and_takes_keys() {
    let f = start();
    let mut host = local_host();
    host.rex_enabled = false;
    f.store.upsert_host(&host).unwrap();

    let (mut ws, _, _) = pair(&f).await;
    let r = call(&mut ws, 2, "workstream.create", json!({"title": "Live", "cwd": "/tmp"})).await;
    let wid = r["result"]["id"].as_str().unwrap().to_string();
    let r = call(
        &mut ws,
        3,
        "session.create",
        json!({
            "workstream_id": wid,
            "command": ["sh", "-c", "printf 'hello-remote\\n'; read line; printf 'got:%s\\n' \"$line\"; sleep 30"],
        }),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let sid = r["result"]["id"].as_str().unwrap().to_string();

    let r = call(&mut ws, 4, "terminal.subscribe", json!({"session_id": sid})).await;
    assert_eq!(r["ok"], true, "{r}");

    let screen_text = |frame: &Value| -> String {
        frame["lines"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|l| l["spans"].as_array().unwrap().iter())
            .map(|s| s["text"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut first = true;
    let mut sent = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        assert!(tokio::time::Instant::now() < deadline, "never saw the echoed input");
        let v = next(&mut ws).await.expect("socket closed");
        if v["event"] != "terminal.frame" {
            continue;
        }
        let frame = &v["data"];
        assert_eq!(frame["session_id"], sid.as_str());
        if first {
            assert_eq!(frame["full"], true, "the first frame is full");
            first = false;
        }
        let text = screen_text(frame);
        if text.contains("got:typed-on-phone") {
            break;
        }
        if !sent && text.contains("hello-remote") {
            send(&mut ws, 5, "session.send", json!({"session_id": sid, "data": "typed-on-phone"})).await;
            sent = true;
        }
    }

    let r = call(&mut ws, 6, "session.screen", json!({"session_id": sid})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["result"]["cols"].as_u64().unwrap() > 0);
    call(&mut ws, 7, "session.stop", json!({"session_id": sid})).await;
}

/// The next `terminal.frame` that `pred` accepts.
async fn frame_where(ws: &mut Client, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        assert!(tokio::time::Instant::now() < deadline, "never saw a frame with {what}");
        let v = next(ws).await.expect("socket closed");
        if v["event"] == "terminal.frame" && pred(&v["data"]) {
            return v["data"].clone();
        }
    }
}

fn frame_text(frame: &Value) -> String {
    frame["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            l["spans"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["text"].as_str().unwrap())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_phone_resizes_the_terminal_until_it_leaves() {
    let f = start();
    let mut host = local_host();
    host.rex_enabled = false;
    f.store.upsert_host(&host).unwrap();

    let (mut ws, token, _) = pair(&f).await;
    let r = call(&mut ws, 2, "workstream.create", json!({"title": "Sized", "cwd": "/tmp"})).await;
    let wid = r["result"]["id"].as_str().unwrap().to_string();
    let r = call(
        &mut ws,
        3,
        "session.create",
        json!({
            "workstream_id": wid,
            // Prints the size the program sees each time the terminal is resized.
            "command": ["sh", "-c", "trap 'echo size=$(stty size)' WINCH; echo ready; while :; do sleep 0.05; done"],
        }),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let sid = r["result"]["id"].as_str().unwrap().to_string();

    call(&mut ws, 4, "terminal.subscribe", json!({"session_id": sid})).await;
    let first = frame_where(&mut ws, "ready", |fr| frame_text(fr).contains("ready")).await;
    let desktop_cols = first["cols"].as_u64().unwrap();
    assert_eq!(first["remote_sized"], false);

    let r = call(&mut ws, 5, "terminal.resize", json!({"session_id": sid, "cols": 50, "rows": 20})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"], json!({"cols": 50, "rows": 20}));
    // The program itself sees the new size.
    let sized = frame_where(&mut ws, "the phone's size", |fr| {
        fr["cols"] == 50 && fr["remote_sized"] == true && frame_text(fr).contains("size=20 50")
    })
    .await;
    assert_eq!(sized["rows"], 20);

    // Out-of-range sizes are clamped rather than refused.
    let r = call(&mut ws, 6, "terminal.resize", json!({"session_id": sid, "cols": 1, "rows": 1})).await;
    assert_eq!(r["result"], json!({"cols": 20, "rows": 5}));

    // Leaving gives the desktop its size back.
    drop(ws);
    let mut again = connect(f.server.local_addr(), &f.fingerprint).await.unwrap();
    let r = call(&mut again, 1, "hello", json!({"token": token, "protocol": 1})).await;
    assert_eq!(r["ok"], true, "{r}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let r = call(&mut again, 2, "session.screen", json!({"session_id": sid})).await;
        if r["result"]["remote_sized"] == false {
            assert_eq!(r["result"]["cols"].as_u64().unwrap(), desktop_cols);
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "the size was never released: {r}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // An explicit release works too.
    call(&mut again, 3, "terminal.resize", json!({"session_id": sid, "cols": 60, "rows": 20})).await;
    let r = call(&mut again, 4, "terminal.release", json!({"session_id": sid})).await;
    assert_eq!(r["result"], json!({"released": true}));
    let r = call(&mut again, 5, "session.screen", json!({"session_id": sid})).await;
    assert_eq!(r["result"]["remote_sized"], false);
    assert_eq!(r["result"]["cols"].as_u64().unwrap(), desktop_cols);

    call(&mut again, 6, "session.stop", json!({"session_id": sid})).await;
}
