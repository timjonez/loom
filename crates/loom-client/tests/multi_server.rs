use base64::Engine as _;
use loom_client::{MultiServerPool, ServerEndpoint, ServerEvent, pair_remote, probe_fingerprint};
use loom_core::control::{
    DirListParams, SessionCreateParams, SessionInputParams, SessionView, WorkstreamCreateParams,
    WorkstreamView,
};
use loom_core::dirs::DirListing;
use loom_core::hosts::local_host;
use loom_core::store::SqliteStore;
use loom_remote::RemoteSettings;
use loom_server::{LoomServer, ServerConfig, TrackerPluginView};
use serde_json::{Value, json};
use std::time::Duration;

async fn start_test_server(
    dir: &std::path::Path,
    enable_wss: bool,
) -> (LoomServer, Option<(String, String)>) {
    let store = SqliteStore::open_in_memory().unwrap();
    let mut host = local_host();
    // Use plain PTY in tests so we don't depend on a running Rex daemon.
    host.rex_enabled = false;
    store.upsert_host(&host).unwrap();

    let cfg = ServerConfig {
        db_path: dir.join("loom.db"),
        config_dir: dir.join("config"),
        socket_path: dir.join("control.sock"),
        enable_notifications: false,
        reattach_sessions: false,
        background_tracker_sync: false,
    };
    let server = LoomServer::start_with_store(store, cfg).await.unwrap();
    // Keep rex_enabled = false after start_with_store upserts local_host().
    let mut host = local_host();
    host.rex_enabled = false;
    server.store().upsert_host(&host).unwrap();

    let wss_info = if enable_wss {
        server
            .remote()
            .update_settings(RemoteSettings {
                enabled: true,
                bind_address: Some("127.0.0.1".into()),
                port: 0,
            })
            .unwrap();
        let status = server.remote().status();
        assert!(status.listening, "remote WSS should be listening: {:?}", status.error);
        Some((status.address.unwrap(), status.fingerprint.unwrap()))
    } else {
        None
    };

    (server, wss_info)
}

#[tokio::test]
async fn multi_server_pool_merges_unix_and_wss_and_streams_raw_terminal_bytes() {
    let dir_local = tempfile::tempdir().unwrap();
    let dir_remote = tempfile::tempdir().unwrap();

    let (local_srv, _) = start_test_server(dir_local.path(), false).await;
    let (remote_srv, wss_info) = start_test_server(dir_remote.path(), true).await;
    let (remote_addr, remote_fp) = wss_info.unwrap();

    // Verify fingerprint probing matches the server's self-signed cert.
    let probed_fp = probe_fingerprint(&remote_addr).await.unwrap();
    assert_eq!(probed_fp, remote_fp);

    // Pair with the remote server using a one-time pairing code.
    let pairing = remote_srv.remote().begin_pairing().unwrap();
    let welcome = pair_remote(&remote_addr, &pairing.code, "test-desktop", &remote_fp)
        .await
        .unwrap();
    assert_eq!(welcome.protocol, 2);
    assert_eq!(welcome.server_id.as_deref(), Some(remote_srv.server_id().unwrap().as_str()));
    let token = welcome.token.expect("pair must return bearer token");

    // Connect MultiServerPool to BOTH servers simultaneously.
    let pool = MultiServerPool::new();
    pool.add_server(
        "local",
        "Local",
        ServerEndpoint::Unix {
            path: local_srv.socket_path().to_path_buf(),
        },
    )
    .await;
    pool.add_server(
        "remote-1",
        "Remote Box",
        ServerEndpoint::Wss {
            address: remote_addr,
            fingerprint: remote_fp,
            token,
        },
    )
    .await;

    let local_info = pool.wait_connected("local", Duration::from_secs(5)).await.unwrap();
    let remote_info = pool.wait_connected("remote-1", Duration::from_secs(5)).await.unwrap();
    assert_eq!(local_info.server_id, local_srv.server_id().unwrap());
    assert_eq!(remote_info.server_id, remote_srv.server_id().unwrap());
    assert_ne!(local_info.server_id, remote_info.server_id);

    // Create one workstream on each server and verify merged list.
    let ws_local: WorkstreamView = pool
        .call(
            "local",
            "workstream.create",
            &WorkstreamCreateParams {
                title: "Local WS".into(),
                host_id: None,
                cwd: "/tmp".into(),
                details: None,
                profile_id: None,
            },
        )
        .await
        .unwrap();
    let ws_remote: WorkstreamView = pool
        .call(
            "remote-1",
            "workstream.create",
            &WorkstreamCreateParams {
                title: "Remote WS".into(),
                host_id: None,
                cwd: "/tmp".into(),
                details: None,
                profile_id: None,
            },
        )
        .await
        .unwrap();

    let merged = pool.list_workstreams(false).await;
    assert_eq!(merged.len(), 2);
    assert!(merged.iter().any(|w| w.server_key == "local" && w.item.id == ws_local.id));
    assert!(merged.iter().any(|w| w.server_key == "remote-1" && w.item.id == ws_remote.id));

    // Verify new Protocol v2 RPCs (`dir.list`, `tracker.plugins`) over WSS & Unix.
    let listing: DirListing = pool
        .call("remote-1", "dir.list", &DirListParams { path: "/tmp".into() })
        .await
        .unwrap();
    assert_eq!(listing.path, "/tmp");

    let plugins: Vec<TrackerPluginView> = pool
        .call("local", "tracker.plugins", &json!({}))
        .await
        .unwrap();
    assert!(plugins.iter().any(|p| p.id == "linear"));
    assert!(plugins.iter().any(|p| p.id == "huly"));

    // Launch a live PTY session on the remote WSS server and verify raw byte streaming!
    let mut events = pool.subscribe_events();
    let sess: SessionView = pool
        .call(
            "remote-1",
            "session.create",
            &SessionCreateParams {
                workstream_id: ws_remote.id.clone(),
                title: Some("pty-test".into()),
                host_id: None,
                cwd: Some("/tmp".into()),
                use_worktree: false,
                launch: true,
                command: vec!["/bin/sh".into()],
            },
        )
        .await
        .unwrap();

    let sub: Value = pool
        .call(
            "remote-1",
            "terminal.stream.subscribe",
            &json!({"session_id": sess.id}),
        )
        .await
        .unwrap();
    assert_eq!(sub["subscribed"], true);

    // Wait for initial TerminalStreamInit event.
    let mut got_init = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(ServerEvent::TerminalStreamInit { server_key, init })) =
            tokio::time::timeout(Duration::from_millis(500), events.recv()).await
            && server_key == "remote-1"
            && init.session_id == sess.id
        {
            got_init = true;
            break;
        }
    }
    assert!(got_init, "should receive terminal.stream.init after subscribe");

    // Write a command and verify live raw bytes stream back over WSS!
    let _: Value = pool
        .call(
            "remote-1",
            "session.input",
            &SessionInputParams {
                session_id: sess.id.clone(),
                data: "echo LOOM_RAW_STREAM_OK\n".into(),
            },
        )
        .await
        .unwrap();

    let mut received = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(ServerEvent::TerminalBytes { server_key, chunk })) =
            tokio::time::timeout(Duration::from_millis(500), events.recv()).await
            && server_key == "remote-1"
            && chunk.session_id == sess.id
        {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&chunk.data_b64)
                .unwrap();
            received.extend_from_slice(&bytes);
            if String::from_utf8_lossy(&received).contains("LOOM_RAW_STREAM_OK") {
                break;
            }
        }
    }
    assert!(
        String::from_utf8_lossy(&received).contains("LOOM_RAW_STREAM_OK"),
        "expected LOOM_RAW_STREAM_OK in streamed bytes, got: {:?}",
        String::from_utf8_lossy(&received)
    );

    let _: Value = pool
        .call("remote-1", "session.stop", &json!({"session_id": sess.id}))
        .await
        .unwrap();
}
