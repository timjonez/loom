use loom_core::control::client::ControlClient;
use loom_core::control::{ServerInfo, WorkstreamCreateParams, WorkstreamListParams, WorkstreamView};
use loom_core::store::SqliteStore;
use loom_server::{LoomServer, ServerConfig};
use serde_json::{Value, json};

#[tokio::test]
async fn loomd_serves_control_socket_server_info_workstreams_and_remote_extension() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("control.sock");
    let cfg = ServerConfig {
        db_path: dir.path().join("loom.db"),
        config_dir: dir.path().join("config"),
        socket_path: sock.clone(),
        enable_notifications: false,
        reattach_sessions: false,
        background_tracker_sync: false,
    };
    let store = SqliteStore::open_in_memory().unwrap();
    let server = LoomServer::start_with_store(store, cfg).await.unwrap();
    let expected_server_id = server.server_id().unwrap();

    let sock_for_client = sock.clone();
    let (info, created, list, remote_status) = tokio::task::spawn_blocking(move || {
        let mut client = ControlClient::connect(&sock_for_client).unwrap();
        let ping: Value = client.call("ping", &json!({})).unwrap();
        assert_eq!(ping["ok"], true);

        let info: ServerInfo = client.call("server.info", &json!({})).unwrap();
        let created: WorkstreamView = client
            .call(
                "workstream.create",
                &WorkstreamCreateParams {
                    title: "Daemon test".into(),
                    host_id: None,
                    cwd: "/tmp".into(),
                    details: None,
                    profile_id: None,
                },
            )
            .unwrap();
        let list: Vec<WorkstreamView> = client
            .call(
                "workstream.list",
                &WorkstreamListParams {
                    include_archived: false,
                    profile_id: None,
                },
            )
            .unwrap();
        let remote_status: Value = client.call("remote.status", &json!({})).unwrap();
        (info, created, list, remote_status)
    })
    .await
    .unwrap();

    assert_eq!(info.server_id, expected_server_id);
    assert!(!info.hostname.is_empty());
    assert!(!info.loom_version.is_empty());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, created.id);
    assert_eq!(list[0].title, "Daemon test");
    assert_eq!(remote_status["enabled"], false);

    drop(server);
    assert!(!sock.exists(), "dropping LoomServer should remove its control socket");
}
