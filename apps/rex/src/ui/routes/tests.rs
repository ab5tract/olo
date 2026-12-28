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
