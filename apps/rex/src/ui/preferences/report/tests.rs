use super::*;
use crate::ui::client_tests::Desk;
use olo_kit::lint::drawn;

const WAIT: Duration = Duration::from_secs(5);

fn inspect(desk: &Desk) -> WindowHandle<Inspector> {
    let command = drawn(&desk.window, |cx| cx.update_main_view(|view: &mut RexWindow, cx| view.run_command("client.diagnostics", None, cx)).unwrap());
    let result = desk.hub.rt.block_on(async { tokio::time::timeout(WAIT, command.finish()).await.unwrap().unwrap_or_else(|e| panic!("{}", e.message)) });
    assert_eq!(result, Value::Null);
    let until = Instant::now() + WAIT;
    loop {
        let mut windows = olo_kit::ask_windows(WAIT, |cx| (cx.window_title() == olo_kit::words::of_text(TITLE)).then(|| olo_kit::LocalWindow::<Inspector>::of(cx).handle(cx)));
        if let Some(window) = windows.pop() {
            assert!(windows.is_empty());
            return window;
        }
        assert!(Instant::now() < until, "No report window");
        std::thread::yield_now();
    }
}

fn page(window: &WindowHandle<Inspector>) -> (String, String) {
    drawn(window, |cx| {
        assert!(olo_kit::agent::tree(cx).nodes.is_empty());
        let nodes = cx.agent_nodes();
        let selected = nodes.iter().find(|n| n.role == "Tab" && n.selected == Some(true)).unwrap();
        let content = nodes.iter().find(|n| n.role == "Document").unwrap();
        (selected.name.as_ref().unwrap().to_string(), content.value.as_ref().unwrap().to_string())
    })
}

#[test]
fn the_protected_report_selects_requested_pages_and_omits_private_host_details() {
    let Some(desk) = Desk::open_otalk("ui::preferences::report::tests::the_protected_report_selects_requested_pages_and_omits_private_host_details") else { return };
    let layout = ReportBook::new(vec![
        ReportPage { title: "Versionen".into(), fields: vec![("server".into(), "Server".into())] },
        ReportPage { title: "Arbeitsbereich".into(), fields: vec![("warnings".into(), "Tastatur".into())] },
        ReportPage { title: "API".into(), fields: vec![("api".into(), "Ausgewählt".into()), ("server_max".into(), "Höchste Server-API".into())] },
    ])
    .unwrap();
    ReportBook::install(Some(layout));
    {
        let mut state = desk.hub.state.lock().unwrap();
        let host = state.hosts.get_mut("local").unwrap();
        host.server_version = Some(olo_rex_client::ServerVersion { version: "1.0.1".into(), api_revision: 75, commit: "private revision".into(), ..Default::default() });
        host.keymap_diagnostics.push(olo_rex_client::KeymapDiagnostic { message: "private message".into(), ..Default::default() });
    }

    for developer in [false, true] {
        let command = drawn(&desk.window, move |cx| cx.update_main_view(|w: &mut RexWindow, cx| w.run_command("client.setting.developer.mode.enabled", Some(json!({"value":developer})), cx)).unwrap());
        assert_eq!(desk.hub.rt.block_on(async { tokio::time::timeout(WAIT, command.finish()).await.unwrap() }).unwrap_or_else(|e| panic!("{}", e.message)), developer);
        let window = inspect(&desk);
        assert_eq!(page(&window), ("Versionen".into(), "Server · 1.0.1".into()));
        let next = || drawn(&window, |cx| cx.headless_key("ctrl-tab")).recv_timeout(WAIT).unwrap();
        next();
        if developer {
            assert_eq!(page(&window), ("Arbeitsbereich".into(), "Tastatur · 1".into()));
            next();
        }
        assert_eq!(page(&window), ("API".into(), "Ausgewählt · 19\nHöchste Server-API · 75".into()));
        let at = drawn(&window, |cx| cx.agent_nodes().into_iter().find(|n| n.role == "Tab").unwrap().bounds.center());
        for down in [true, false] {
            drawn(&window, move |cx| cx.headless_button(at, MouseButton::Left, down)).recv_timeout(WAIT).unwrap();
        }
        assert_eq!(page(&window).0, "Versionen");
        drawn(&window, |cx| cx.close_window_seen()).recv_timeout(WAIT).unwrap();
    }
}
