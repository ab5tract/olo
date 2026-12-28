use super::*;
use crate::ui::client_tests::Desk;
use olo_kit::{lint, words};
use std::time::{Duration, Instant};

#[test]
fn route_and_forward_fields_are_distinct_and_cancel_with_the_caller() {
    let Some(desk) = Desk::open("ui::routes::tests::route_and_forward_fields_are_distinct_and_cancel_with_the_caller") else { return };
    let pin = desk.hub.listener_host("local").unwrap();
    let window = olo_kit::open_window(WindowOptions::new("Routes and Forwards", 552., 480.).dialog(), move |cx| {
        let mut panel = Panel::new(pin, cx);
        panel.host.sessions = vec![("first".into(), "Web".into()), ("second".into(), "Tools".into())];
        panel.routes = vec!["https://alice@dev".into(), "ssh://alice@dev".into()];
        panel.active.push(Row { id: ForwardId::Port("fixture".into()), name: "127.0.0.1:8123".into(), detail: "Web".into() });
        panel
    });
    lint::drawn(&window, |_| ());
    let fields = lint::nodes(&window);
    for (role, label) in [
        ("TextInput", "Preferred route"),
        ("TextInput", "Listener"),
        ("TextInput", "Destination"),
        ("ComboBox", "Saved routes"),
        ("ComboBox", "Open forwards"),
        ("ComboBox", "Session:"),
        ("ComboBox", "Listen on:"),
        ("ComboBox", "Close:"),
    ] {
        let name = words::label_name(words::tr(label));
        let count = fields.iter().filter(|n| n.role == role && n.name.as_deref() == Some(name) && n.enabled).count();
        assert_eq!(count, 1, "{role} {name}");
    }

    let (permit, submission) = Permit::test(Instant::now() + Duration::from_secs(30));
    let (reply, result) = tokio::sync::oneshot::channel();
    let admission = permit.clone();
    lint::drawn(&window, move |cx| {
        cx.update_main_view(|panel: &mut Panel, cx| {
            panel.requested = Some(Requested { stop: false, reply, permit: admission });
            cx.invalidate();
        })
        .unwrap();
    });
    permit.prompt(&window).unwrap();
    lint::drawn(&window, |_| ());
    let names: Vec<_> = lint::nodes(&window).into_iter().filter(|n| n.role == "TextInput").filter_map(|n| n.name).collect();
    assert_eq!(names.len(), 2);
    for label in ["Listener", "Destination"] {
        assert!(names.iter().any(|s| s == words::tr(label)));
    }
    submission.cancel();
    assert!(permit.begin().is_err());
    let dismissed = desk.hub.rt.block_on(async { tokio::time::timeout(Duration::from_secs(5), result).await }).unwrap();
    assert!(dismissed.is_err());
}

#[test]
fn the_update_panel_names_the_installation_and_protects_active_work() {
    use crate::server::{Managed, demo};
    use olo_rex_client::manage::upgrade::Installation;
    use olo_rex_panels::server_panel::{SERVER_WIDTH, ServerDo, render_server_panel};
    use std::sync::mpsc;

    let test = "ui::routes::tests::the_update_panel_names_the_installation_and_protects_active_work";
    if !crate::ui::client_tests::isolated(test, false) {
        return;
    }
    let _lint = lint::Lint::new();
    words::set("en");

    // Keep the real panel and its keyboard defaults. The buttons can
    // only send their choice to this test.
    struct Review(Managed, widgets::ListModel, mpsc::Sender<ServerDo>);
    impl olo_rex_panels::Holds for Review {}
    impl View for Review {
        type Message = ();

        fn body(&mut self, cx: &mut Cx<Self>) -> Element {
            let sent = self.2.clone();
            render_server_panel(cx, &self.0, 0., &self.1, &Default::default(), None, None, move |action, _| sent.send(action.clone()).unwrap(), |_, _| {}, |_, _| {}, |_, _| {}, |_, _| {}, |_, _| {})
        }
    }

    for stage in ["confirm-update", "confirm-channel", "personal", "checking-update", "working", "failed-update", "pending-update"] {
        let mut record = demo(if stage == "personal" { "confirm-update" } else { stage }).unwrap();
        let host = record.server.as_mut().unwrap();
        if stage == "personal" {
            host.facts.login.active = false;
            host.upgrade.method = Some(Installation::User);
            host.upgrade.path = "~/.local/bin/rex".into();
        } else if stage.starts_with("confirm-") {
            host.facts.shared.active = true;
            host.sessions.push(("rex".into(), 3));
        }
        let (send, reply) = mpsc::channel();
        let options = WindowOptions::new("Rex Server", SERVER_WIDTH, 120.).dialog();
        let window = olo_kit::open_window(options, move |_| Review(record, widgets::ListModel::new(false), send));
        lint::settle(&window);
        let nodes = lint::nodes(&window);
        let visible = || nodes.iter().filter(|n| !n.offscreen);
        let text = visible().filter_map(|n| n.name.as_deref()).collect::<Vec<_>>().join(" ");
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let shows = |part: &str| assert!(text.contains(part), "{stage} omitted {part} from {text}");
        let enabled = |title: &str| visible().find(|n| n.role == "Button" && n.name.as_deref() == Some(title)).unwrap_or_else(|| panic!("{stage} omitted {title}")).enabled;
        match stage {
            "confirm-update" | "confirm-channel" => {
                shows("root@build.example");
                shows("/usr/bin/rex");
                shows("/var/backups/olo-rex");
                shows("Open shared sessions: 3.");
                shows("Each account keeps its running server");
                if stage == "confirm-channel" {
                    shows("This is a downgrade.");
                    shows("APT · stable · 1.0.1 · API 31");
                    assert!(enabled("Change Channel"));
                } else {
                    shows("Save everyone’s work");
                    shows("APT · snapshot · 1.1.0-snapshot.3930 · API 75");
                    assert!(enabled("Update"));
                }
                assert!(enabled("Cancel"));
                lint::drawn(&window, |cx| cx.headless_key("enter")).recv_timeout(Duration::from_secs(5)).unwrap();
                assert_eq!(reply.recv_timeout(Duration::from_secs(5)).unwrap(), ServerDo::Back);
            }
            "personal" => {
                shows("alice@build.example");
                shows("~/.local/bin/rex");
                shows("~/.local/state/olo/rex-upgrades");
                assert!(!text.contains("root@") && !text.contains("/var/backups"));
            }
            "checking-update" => assert!(enabled("Cancel")),
            "working" => assert!(!enabled("Cancel")),
            "failed-update" => {
                shows("Check the installed and running versions");
                assert!(enabled("OK"));
            }
            "pending-update" => {
                shows("Installed 1.1.0-snapshot.3930");
                shows("Running 1.1.0-snapshot.3927");
                shows("Activation pending.");
                assert!(!enabled("Update…"));
            }
            _ => unreachable!(),
        }
        assert!(reply.try_recv().is_err());
        window.close();
    }
}

#[test]
fn a_route_confirmation_cannot_follow_a_saved_host_to_a_new_connection() {
    let Some(desk) = Desk::open("ui::routes::tests::a_route_confirmation_cannot_follow_a_saved_host_to_a_new_connection") else { return };
    let profile = crate::test_dir::new("rex-preferred-route-");
    let _client = crate::HostedRex::prepare(profile.path()).unwrap();
    let key = "studio";
    let address = "http://127.0.0.1:8123";
    let alternative = "http://127.0.0.1:8124";
    let (first, _one) = desk.hub.rt.block_on(desk.hub.test_replies());
    let (second, _two) = desk.hub.rt.block_on(desk.hub.test_replies());
    {
        let mut state = desk.hub.state.lock().unwrap();
        let mut host = crate::hub::HostRuntime::test_connected(key, Default::default());
        host.endpoint_raw = address.into();
        host.control = Some(first);
        host.server_status = Some(olo_rex_client::ServerStatus { host_id: Some("server-a".into()), ..Default::default() });
        state.hosts.insert(key.into(), host);
        let record = olo_protocol::RexHost { id: key.into(), label: key.into(), endpoint: address.into(), ..Default::default() };
        crate::shared::apply(&olo_protocol::RexSettings { hosts: vec![record], ..Default::default() }, &mut state.settings);
    }
    let shown = desk.hub.listener_host(key).unwrap();
    {
        // Replace the connection without changing the displayed ID, label or address.
        let mut state = desk.hub.state.lock().unwrap();
        let host = state.hosts.get_mut(key).unwrap();
        host.control = Some(second);
        host.server_status.as_mut().unwrap().host_id = Some("server-b".into());
    }
    assert!(desk.hub.prefer_route(&shown, alternative).is_err());
    assert!(desk.hub.state.lock().unwrap().settings.route_choices.is_empty());

    let current = desk.hub.listener_host(key).unwrap();
    assert!(desk.hub.prefer_route(&current, "http://other@127.0.0.1:8124").is_err());
    desk.hub.prefer_route(&current, alternative).unwrap();
    assert!(desk.hub.prefer_route(&current, address).is_err(), "an older question must not overwrite the newer choice");
    let state = desk.hub.state.lock().unwrap();
    let choice = &state.settings.route_choices[key];
    assert_eq!(choice.host_id, "server-b");
    assert_eq!(choice.endpoints[0], alternative);
    assert_eq!(state.hosts[key].endpoint_raw, address);
    drop(state);

    // An offline user may still switch back to a previously verified route.
    {
        let mut state = desk.hub.state.lock().unwrap();
        let host = state.hosts.get_mut(key).unwrap();
        host.control = None;
        host.server_status = None;
        host.conn_state = crate::hub::HostConnState::Disconnected;
        host.screens_conn_id = 0;
    }
    let offline = desk.hub.listener_host(key).unwrap();
    desk.hub.prefer_route(&offline, address).unwrap();
    assert_eq!(desk.hub.state.lock().unwrap().settings.route_choices[key].endpoints[0], address);
}
