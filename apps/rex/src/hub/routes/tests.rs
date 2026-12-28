use super::*;

#[tokio::test]
async fn a_custom_socket_error_keeps_the_path_private_and_preserves_other_failures() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("agent.sock");
    let mut endpoint = RexEndpoint::parse_login("ssh://alice@example.test", Default::default(), None).unwrap();
    let denied = RexError::SshRefused("alice@example.test:22".into());
    let base = denied.to_string();
    assert_eq!(login_error(&endpoint, &denied, Some(AgentIssue::Empty), None).await, base);
    let RexEndpoint::Ssh { target, .. } = &mut endpoint else { unreachable!() };
    target.agent_socket = Some(path.clone());
    let cancelled = RexError::Ssh("SSH authentication cancelled".into());
    assert_eq!(login_error(&endpoint, &cancelled, Some(AgentIssue::Unavailable), None).await, cancelled.to_string());
    let unavailable = olo_kit::words::tr("The custom SSH agent socket is unavailable. Check the path in Preferences.");
    assert_eq!(login_error(&endpoint, &denied, Some(AgentIssue::Unavailable), None).await, format!("{base}. {unavailable}"));
    std::fs::write(&path, []).unwrap();
    assert_eq!(login_error(&endpoint, &denied, None, None).await, base);
    let wrong = olo_kit::words::tr("The custom SSH agent path doesn’t point to a socket.");
    assert_eq!(login_error(&endpoint, &denied, Some(AgentIssue::Unavailable), None).await, format!("{base}. {wrong}"));
    std::fs::remove_file(&path).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
    assert_eq!(login_error(&endpoint, &denied, None, None).await, base);
    let empty = olo_kit::words::tr("The custom SSH agent has no keys. Add a key or unlock the agent.");
    let stopped = olo_kit::words::tr("The custom SSH agent didn’t respond. Start it or choose another socket in Preferences.");
    assert_eq!(login_error(&endpoint, &denied, Some(AgentIssue::Empty), None).await, format!("{base}. {empty}"));
    assert_eq!(login_error(&endpoint, &denied, Some(AgentIssue::Unavailable), None).await, format!("{base}. {stopped}"));
}

#[tokio::test]
async fn an_agent_failure_names_the_provider_used_by_that_attempt() {
    use crate::settings::otalk::{SettingsModel, agents};
    let dir = crate::test_dir::with_limit("rex-sockets-", 88);
    let mut model = SettingsModel::from_native(&Default::default());
    let mut endpoint = RexEndpoint::parse_login("ssh://guest@example.test", Default::default(), None).unwrap();
    for (token, _) in agents::PROVIDERS {
        let socket = dir.path().join(token);
        drop(std::os::unix::net::UnixDatagram::bind(&socket).unwrap());
        model.save_socket(token, socket.to_str().unwrap()).unwrap();
    }
    model.apply(agents::SOCKET, &serde_json::json!({"value":dir.path().join("custom")})).unwrap();
    assert_eq!(configured_agent(&model), (None, None));
    model.apply(agents::AGENT, &serde_json::json!({"value":"1password"})).unwrap();
    let (socket, provider) = configured_agent(&model);
    let RexEndpoint::Ssh { target, .. } = &mut endpoint else { unreachable!() };
    target.agent_socket = socket;
    assert_eq!(olo_rex_client::ssh::resolve_agent_socket(target.agent_socket.as_deref()), Some(dir.path().join("1password")));
    model.apply(agents::AGENT, &serde_json::json!({"value":"bitwarden"})).unwrap();
    assert_eq!(configured_agent(&model), (Some(dir.path().join("bitwarden")), Some("Bitwarden")));
    let denied = RexError::SshRefused("guest@example.test:22".into());
    let cancelled = RexError::Ssh("SSH authentication cancelled".into());
    for issue in [AgentIssue::Empty, AgentIssue::Unavailable] {
        let message = login_error(&endpoint, &denied, Some(issue), provider).await;
        assert!(message.contains("1Password") && !message.contains("Bitwarden") && !message.contains(dir.path().to_str().unwrap()));
        assert_eq!(login_error(&endpoint, &cancelled, Some(issue), provider).await, cancelled.to_string());
    }
    assert_eq!(login_error(&endpoint, &denied, None, provider).await, denied.to_string());
}

#[test]
fn account_qualification_does_not_copy_access_to_another_account() {
    let owner = account("ssh://alice@dev").unwrap();
    assert_eq!(account("https://alice@dev").unwrap(), owner);
    assert_eq!(account("tailnet+https://alice@dev").unwrap(), owner);
    assert_ne!(account("pair://bo@device").unwrap(), owner);
    assert_ne!(account("https://dev").unwrap(), owner);
    assert!(account("unix:///some/socket").is_err());
}

#[test]
fn repeated_routes_keep_the_account_and_transport_distinct() {
    assert_eq!(canonical("ssh://alice@box").unwrap(), canonical("alice@box").unwrap());
    assert_eq!(canonical("box.example").unwrap(), canonical("https://box.example:443/").unwrap());
    assert_eq!(canonical("box.example:7297").unwrap(), canonical("http://box.example").unwrap());
    assert_eq!(canonical("foo://alice@studio").unwrap(), canonical("net+foo://alice@studio").unwrap());
    assert_ne!(canonical("ssh://alice@box").unwrap(), canonical("ssh://bob@box").unwrap());
    assert_ne!(canonical("https://box.example").unwrap(), canonical("http://box.example").unwrap());
    let (plug, _) = relay("foo://studio").unwrap().unwrap();
    assert!(authorized(&plug, &ServerStatus::default(), true).is_err());
    assert!(canonical("rex://invite/secret").is_err());
}

#[test]
fn relay_routes_require_local_authority() {
    let tailnet = RelayRoute::Tailnet { host: "box".into(), port: 443, tls: true };
    let mut status = ServerStatus::default();
    assert!(authorized(&tailnet, &status, false).is_err());
    assert!(authorized(&tailnet, &status, true).is_ok());
    status.device_policy = Some(serde_json::from_str(r#"{"tailscale":{"allowed":false,"reason":"Pair first."}}"#).unwrap());
    assert!(authorized(&tailnet, &status, true).unwrap_err().to_string().contains("Pair first."));
    assert!(authorized(&RelayRoute::Plugin { address: "net://dev".into() }, &status, false).is_err());
    status.device_policy = Some(serde_json::from_str(r#"{"remote_access":{"allowed":false}}"#).unwrap());
    assert!(authorized(&RelayRoute::Pairing { server: "server:one".into() }, &status, true).is_err());
}

#[test]
fn a_plugin_route_tracks_the_current_connection_and_device_policy() {
    let hub = RexHub::test_offline(|_| {});
    let (old, _first) = hub.rt.block_on(hub.test_requests_at(Some(75)));
    let (current, _second) = hub.rt.block_on(hub.test_requests_at(Some(75)));
    let mut local = super::super::HostRuntime::test_connected("local", Default::default());
    local.is_local = true;
    local.control = Some(current.clone());
    local.server_status = Some(ServerStatus::default());
    hub.state.lock().unwrap().hosts.insert("local".into(), local);
    let route = RelayRoute::Plugin { address: "net://fixture".into() };
    let allowed = || {
        let state = hub.state.lock().unwrap();
        authorized(&route, state.hosts["local"].server_status.as_ref().unwrap(), false)
    };
    let change = |control: &olo_rex_client::ControlClient, seq, plugins: serde_json::Value| {
        hub.rt.block_on(hub.test_event_at(control, seq, "network_plugins_changed", serde_json::json!({"network_plugins":plugins})));
    };
    let ready = serde_json::json!([{"network":"net","state":"ready"}]);
    assert!(allowed().is_err());
    change(&current, 1, ready.clone());
    assert!(allowed().is_ok());
    change(&old, 2, serde_json::Value::Null);
    assert!(allowed().is_ok());
    change(&current, 3, serde_json::json!([{"network":"net","state":"failed"}]));
    assert!(allowed().is_err());
    change(&current, 4, serde_json::Value::Null);
    assert!(hub.state.lock().unwrap().hosts["local"].server_status.as_ref().unwrap().network_plugins.is_empty());
    // A later registration cannot undo an administrator's decision.
    let policy = serde_json::json!({"network_plugins":{"allowed":false,"reason":"Disabled for this device"}});
    hub.state.lock().unwrap().hosts.get_mut("local").unwrap().server_status.as_mut().unwrap().device_policy = Some(serde_json::from_value(policy).unwrap());
    change(&current, 5, ready);
    assert!(allowed().unwrap_err().to_string().contains("Disabled for this device"));
}

#[test]
fn an_ssh_alias_requires_the_same_running_instance_and_account() {
    let hub = RexHub::test_offline(|_| {});
    let (control, _replies) = hub.rt.block_on(hub.test_replies());
    let mut state = hub.state.lock().unwrap();
    for key in ["first", "alias"] {
        let mut h = super::super::HostRuntime::test_connected(key, Default::default());
        h.control = Some(control.clone());
        h.server_status = Some(ServerStatus { host_id: Some("connection".into()), instance_id: "same".into(), ..Default::default() });
        state.hosts.insert(key.into(), h);
        state.host_order.push(key.into());
    }
    assert_eq!(duplicate(&state, "alias").unwrap().key, "first");
    state.hosts.get_mut("first").unwrap().server_status.as_mut().unwrap().host_id = Some("different".into());
    assert!(duplicate(&state, "alias").is_none());
    let other = state.hosts.get_mut("first").unwrap().server_status.as_mut().unwrap();
    other.host_id = Some("connection".into());
    other.instance_id = "different".into();
    assert!(duplicate(&state, "alias").is_none());
}

#[test]
fn cancellation_and_changed_host_keys_wait_for_manual_retry() {
    assert!(needs_attention(&RexError::Ssh("SSH authentication cancelled".into())));
    assert!(needs_attention(&RexError::SshHostChanged { host: "dev".into(), line: 1, path: "known_hosts".into() }));
    assert!(!needs_attention(&RexError::Timeout));
}
