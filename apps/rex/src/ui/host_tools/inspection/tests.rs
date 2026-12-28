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
    assert!(current(&hub, "same", &before));
    hub.state.lock().unwrap().hosts.get_mut("same").unwrap().control = Some(after.clone());
    assert!(!current(&hub, "same", &before));
    assert!(current(&hub, "same", &after));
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
