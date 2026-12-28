use super::*;
use olo_rex_client::{DevicePolicy, ListenerInfo, PairedDevice, PairingRequest, PairingStatus, PolicySetting, TailscaleHttps};
use serde_json::json;

fn value<'a>(rows: &'a Rows, label: &str) -> Option<&'a str> {
    rows.iter().find(|r| r.0 == label).map(|r| r.1.as_ref())
}

#[test]
fn a_permitted_setting_does_not_imply_an_anonymous_listener() {
    let mut status = ServerStatus::default();
    assert_eq!(value(&access_rows(&status), "Device policy"), Some(UNKNOWN));
    status.device_policy = Some(DevicePolicy {
        anonymous: Some(PolicyRule { allowed: true, ..Default::default() }),
        pairing: Some(PolicyRule { allowed: false, reason: Some("private reason".into()), ..Default::default() }),
        restart_required: vec![PolicySetting { name: "private preference".into(), ..Default::default() }],
        ..Default::default()
    });
    status.pairing = Some(PairingStatus {
        request: Some(PairingRequest { code: "private code".into(), ..Default::default() }),
        devices: vec![PairedDevice { name: Some("private device".into()), connected: true, ..Default::default() }, PairedDevice::default()],
        ..Default::default()
    });
    let rows = access_rows(&status);
    assert_eq!(value(&rows, "Listener access"), None);
    assert_eq!(value(&rows, "Device pairing"), Some("Blocked by policy"));
    assert_eq!(value(&rows, "Paired devices"), Some("2"));
    assert_eq!(value(&rows, "Connected devices"), Some("1"));
    assert_eq!(value(&rows, "Changes needing a restart"), Some("1"));
    assert!(!format!("{rows:?}").contains("private"));
    status.listeners = Some(vec![ListenerInfo { admission: Some("anonymous".into()), ..Default::default() }]);
    assert_eq!(value(&access_rows(&status), "Listener access"), Some("Accepts anonymous connections"));
}

#[test]
fn tailnet_reports_keep_login_material_and_addresses_out_of_the_view() {
    let network = TailscaleStatus {
        state: "needs_login".into(),
        dns_name: Some("private.invalid".into()),
        auth_url: Some("https://private.invalid".into()),
        tags: Some(vec!["private".into()]),
        https: Some(TailscaleHttps { state: "pending".into(), ..Default::default() }),
        ..Default::default()
    };
    let rows = network_rows(&network);
    assert!(!format!("{rows:?}").contains("private"));
    assert_eq!(value(&rows, "Server connection"), Some("Sign-in required"));
    assert_eq!(value(&rows, "HTTPS"), Some("Pending"));
    assert_eq!(value(&rows, "Outbound connections"), Some(UNKNOWN));
    let hub = RexHub::test_offline(|_| {});
    let (client, _rpc) = hub.rt.block_on(hub.test_requests_at(Some(75)));
    let mut host = HostRuntime::test_connected("private", Default::default());
    host.server_status = Some(ServerStatus { tailscale: Some(network), ..Default::default() });
    let mut flags = vec![];
    report(&mut flags, &host, &client);
    assert_eq!(flags, ["server", "tailnet", "network-login"]);
    host.tailscale = Some(TailscaleStatus { state: "running".into(), ..Default::default() });
    flags.clear();
    report(&mut flags, &host, &client);
    assert_eq!(flags, ["server", "tailnet"]);
}

#[test]
fn a_reply_from_the_previous_connection_cannot_describe_its_replacement() {
    let hub = RexHub::test_offline(|_| {});
    let (before, _a) = hub.rt.block_on(hub.test_requests_at(Some(75)));
    let (after, _b) = hub.rt.block_on(hub.test_requests_at(Some(75)));
    let mut host = HostRuntime::test_connected("same", Default::default());
    host.control = Some(before.clone());
    hub.state.lock().unwrap().hosts.insert("same".to_owned(), host);
    assert!(current(&hub, "same", &before, Topic::Build));
    hub.state.lock().unwrap().hosts.get_mut("same").unwrap().control = Some(after.clone());
    assert!(!current(&hub, "same", &before, Topic::Build));
    assert!(current(&hub, "same", &after, Topic::Build));
}

#[test]
fn resource_checks_require_the_original_local_server_and_a_supported_api() {
    use olo_rex_client::RexEndpoint;
    let hub = RexHub::test_offline(|_| {});
    let (client, _rpc) = hub.rt.block_on(hub.test_requests_at(Some(75)));
    let (older, mut old_rpc) = hub.rt.block_on(hub.test_requests_at(Some(69)));
    let mut host = HostRuntime::test_connected("local", Default::default());
    host.control = Some(client.clone());
    host.is_local = true;
    host.endpoint = Some(RexEndpoint::Local { autostart: true });
    assert!(connected(&host, Topic::Resources).is_none());
    host.server_socket = Some("/private/rex.sock".into());
    host.control = Some(older.clone());
    assert!(connected(&host, Topic::Resources).is_none());
    assert_eq!(hub.rt.block_on(read(Topic::Resources, &older)).unwrap_err(), NO_RESOURCES);
    assert!(old_rpc.try_recv().is_err());
    host.control = Some(client.clone());
    hub.state.lock().unwrap().hosts.insert("local".into(), host);
    assert!(current(&hub, "local", &client, Topic::Resources));
    hub.state.lock().unwrap().hosts.get_mut("local").unwrap().endpoint = Some(RexEndpoint::Unix("/private/rex.sock".into()));
    assert!(!current(&hub, "local", &client, Topic::Resources));
    assert!(current(&hub, "local", &client, Topic::Build));
}

#[test]
fn a_catalog_without_diagnostics_prevents_the_optional_request() {
    let hub = RexHub::test_offline(|_| {});
    hub.rt.block_on(async {
        let (client, mut requests) = hub.test_requests_at(Some(75)).await;
        let server = async {
            let (request, reply) = requests.recv().await.unwrap();
            assert_eq!(request["method"], "help.all");
            reply.send(json!({"methods":[{"name":"server.status"}]})).unwrap();
        };
        let (help, ()) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(client.call_raw("help.all", None), server) }).await.unwrap();
        help.unwrap();
        assert!(!client.capabilities().can_request_local_diagnostics());
        assert_eq!(read(Topic::Resources, &client).await.unwrap_err(), NO_RESOURCES);
        assert!(matches!(client.call_raw("server.diagnostics", None).await, Err(olo_rex_client::RexError::Unavailable(_))));
        assert!(requests.try_recv().is_err());
    });
}

#[test]
fn local_resource_reports_keep_only_counts_from_the_current_instance() {
    let hub = RexHub::test_offline(|_| {});
    hub.rt.block_on(async {
        let (client, mut requests) = hub.test_requests_at(Some(75)).await;
        let mut data = json!({
            "pid":9,"instance_id":"private instance",
            "counts":{"sessions":1,"windows":2,"blocks":3,"clients":4,"attachments":0,"data_streams":5},
            "process":{"memory_bytes":1234,"open_files":42,"memory_kind":"private"},
            "sessions":{"top":[{"title":"private"}]}, "terminals":{"top":[{"title":"private"}]}
        });
        let server = async {
            let (request, reply) = requests.recv().await.unwrap();
            assert_eq!(request["method"], "server.status");
            reply.send(json!({"pid":9,"instance_id":"private instance"})).unwrap();
            let (request, reply) = requests.recv().await.unwrap();
            assert_eq!(request["method"], "server.diagnostics");
            assert_eq!(request["payload"], json!({}));
            reply.send(data.clone()).unwrap();
        };
        let (answer, ()) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(read(Topic::Resources, &client), server) }).await.unwrap();
        let rows = answer.unwrap();
        assert!(requests.try_recv().is_err());
        assert_eq!(rows.len(), 8);
        assert_eq!(value(&rows, "Memory (bytes)"), Some("1234"));
        assert_eq!(value(&rows, "Open file count"), Some("42"));
        assert_eq!(value(&rows, "Control clients"), Some("4"));
        assert_eq!(value(&rows, "Session attachments"), Some("0"));
        assert!(!format!("{rows:?}").contains("private"));
        let status = ServerStatus { pid: 9, instance_id: "private instance".to_owned(), ..Default::default() };
        data["process"] = json!(null);
        assert_eq!(resource_rows(&status, &data).unwrap().len(), 6);
        data["counts"]["clients"] = json!("private");
        assert_eq!(resource_rows(&status, &data).unwrap_err(), NO_RESOURCES);
        data["pid"] = json!(10);
        assert_eq!(resource_rows(&status, &data).unwrap_err(), GONE);
        data["pid"] = json!(9);
        data["instance_id"] = json!("replacement");
        assert_eq!(resource_rows(&status, &data).unwrap_err(), GONE);
    });
}

#[test]
fn inspecting_a_build_asks_only_for_status_and_version_on_the_selected_connection() {
    let hub = RexHub::test_offline(|_| {});
    hub.rt.block_on(async {
        let (client, mut requests) = hub.test_requests_at(Some(31)).await;
        let server = async {
            let (status, reply) = requests.recv().await.unwrap();
            assert_eq!(status["method"], "server.status");
            reply.send(json!({"pid":321, "instance_id":"private instance", "session_count":3})).unwrap();
            let (version, reply) = requests.recv().await.unwrap();
            assert_eq!(version["method"], "server.version");
            reply.send(json!({"rex_version":"1.0.1","platform":"linux_amd64","commit":"b".repeat(40),"api_revision":75})).unwrap();
        };
        let (answer, ()) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(read(Topic::Build, &client), server) }).await.unwrap();
        let rows = answer.unwrap();
        assert!(requests.try_recv().is_err());
        assert_eq!(value(&rows, "Selected API"), Some("31"));
        assert_eq!(value(&rows, "Running version"), Some("1.0.1"));
        assert_eq!(value(&rows, "Commit"), Some("bbbbbbbbbbbb"));
        assert_eq!(value(&rows, "Process ID"), Some("321"));
        assert_eq!(value(&rows, "Open sessions"), Some("3"));
        assert!(!format!("{rows:?}").contains("private"));
        let broken = ServerVersion { version: "1\nprivate".into(), platform: "/private".into(), commit: "private".repeat(6), ..Default::default() };
        let rows = build_rows(&ServerStatus::default(), Some(&broken), &client.capabilities());
        assert_eq!(value(&rows, "Running version"), Some(UNKNOWN));
        assert!(!format!("{rows:?}").contains("private"));
    });
}
