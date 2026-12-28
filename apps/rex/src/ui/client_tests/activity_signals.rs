//! Real host events in an isolated workspace. The notifier records calls
//! to the kit without opening a desktop connection.
use super::*;
use crate::attention::record::Sent;
use olo_kit::notify::{NoteEvent, NoteId, NoteKind};

fn fixture(test: &str) -> Option<Desk> {
    let desk = Desk::open_otalk(&format!("activity_signals::{test}"))?;
    {
        let mut state = desk.hub.state.lock().unwrap();
        state.host_order = vec!["local".into()];
        state.settings.sidebar_mode = SidebarMode::Activity;
        let host = state.hosts.get_mut("local").unwrap();
        host.server_status = Some(olo_rex_client::ServerStatus { instance_id: "fixture".into(), ..Default::default() });
        host.session_summaries.push(olo_rex_client::SessionSummary { session_id: "s".into(), label: "Studio".into() });
        host.sessions.insert(
            "s".into(),
            serde_json::from_value(json!({
                "session_id":"s", "revision":1, "label":"Studio", "active_window_id":"front",
                "windows":[
                    {"window_id":"front", "label":"Editor", "focused_block_id":"edit",
                     "layers":[{"kind":"tiled","layer_id":"main","blocks":[{"block_id":"edit"}]}]},
                    {"window_id":"job", "label":"Build", "focused_block_id":"task",
                     "layers":[{"kind":"tiled","layer_id":"logs","blocks":[{"block_id":"task"}]}]}
                ]
            }))
            .unwrap(),
        );
        for id in ["edit", "task"] {
            let key = BlockKey { host_key: "local".into(), session_id: "s".into(), block_id: id.into() };
            state.blocks.insert(key, Arc::new(Mutex::new(crate::hub::BlockRuntime::new(40, 10, &TerminalTheme::default()))));
        }
    }
    drawn(&desk.window, |cx| {
        cx.update_main_view(|v: &mut RexWindow, cx| {
            v.side_pane.set_collapsed(false);
            v.message(WinMsg::SelectSession("local".into(), "s".into()), cx);
        })
        .unwrap();
    });
    drawn(&desk.window, |_| ());
    Some(desk)
}

fn command(desk: &Desk, name: &str, args: Value) -> Value {
    let id = name.to_string();
    let run = drawn(&desk.window, move |cx| cx.update_main_view(|v: &mut RexWindow, cx| v.run_command(&id, Some(args), cx)).unwrap());
    let value = desk.hub.rt.block_on(async { tokio::time::timeout(WAIT, run.finish()).await.unwrap().unwrap_or_else(|e| panic!("{name}: {}", e.message)) });
    drawn(&desk.window, |_| ());
    value
}

fn setting(desk: &Desk, id: &str, args: Value) -> Value {
    command(desk, &format!("client.setting.notifications.activity.{id}"), args)
}

fn switch(desk: &Desk, id: &str, value: bool) {
    assert_eq!(setting(desk, id, json!({"value":value})), value);
}

fn report(desk: &Desk, status: Option<&str>) {
    let (event, data) = match status {
        Some(state) => ("program_status_changed", json!({"id":"build", "record":{"state":state,"msg":"Sample task"}})),
        None => ("program_status_removed", json!({"ids":["build"]})),
    };
    desk.event(
        "session_event",
        json!({"session_id":"s","event":{"type":"block_event","payload":{
            "block_id":"task", "creator_name":"com.superlogical.terminal", "event":event, "payload":data
        }}}),
    );
    drawn(&desk.window, |_| ());
}

fn check_rows(desk: &Desk, tab: Option<&'static str>, row: Option<&'static str>, visible: bool) {
    let expected = tab.map_or_else(|| "Build".to_owned(), |s| format!("Build, {}", olo_kit::words::tr(s)));
    let (tabs, tasks) = drawn(&desk.window, |cx| {
        let mut tabs = Vec::new();
        let mut tasks = Vec::new();
        for node in cx.agent_nodes() {
            if node.role == "Tab" && node.selected == Some(false) && node.name.as_ref().is_some_and(|s| s.starts_with("Build")) {
                tabs.push(node.name.unwrap_or_default().to_string());
            } else if node.role == "ListItem" && node.name.as_ref().is_some_and(|s| s.as_ref() == "Build") {
                tasks.push(node.value.map(|v| v.to_string()));
            }
        }
        (tabs, tasks)
    });
    assert_eq!(tabs, [expected]);
    let expected: Vec<_> = visible.then(|| row.map(|text| olo_kit::words::tr(text).to_string())).into_iter().collect();
    assert_eq!(tasks, expected);
    assert_eq!(desk.hub.state.lock().unwrap().hosts["local"].sessions["s"].active_window_id.as_deref(), Some("front"));
}

fn read(desk: &Desk) {
    assert_eq!(command(desk, "client.tab.unread", json!({"block_id":"task","unread":false})), false);
}

fn take() -> Vec<Sent> {
    app().attention.take_sent()
}

#[test]
fn each_program_status_routes_to_the_selected_channels() {
    let Some(desk) = fixture("each_program_status_routes_to_the_selected_channels") else { return };
    for id in ["tab_activity", "dock_badge", "system_notifications", "sounds"] {
        switch(&desk, id, true);
    }
    setting(&desk, "sound_volume", json!({"value":0.25}));
    for (state, tab, row, title, kind, sound, cue) in [
        ("working", "Working", "An agent is working here", "Agent working", NoteKind::Information, "loading", "device-added"),
        ("blocked", "Waiting for approval", "An agent is waiting for you here", "Agent blocked", NoteKind::Important, "attention", "message-new-instant"),
        ("error", "Error", "An agent stopped on an error here", "Agent failed", NoteKind::Error, "error", "dialog-error"),
        ("done", "Done", "An agent has finished here", "Agent finished", NoteKind::Information, "success", "complete"),
    ] {
        let rule = format!("status_{state}");
        for output in ["tabs", "dock_badge", "notifications", "sound", "all", "none"] {
            let enabled = |name| output == name || output == "all";
            let channels = json!({
                "tabs":enabled("tabs"), "dock_badge":enabled("dock_badge"),
                "notifications":enabled("notifications"), "sound":enabled("sound"), "sound_name":sound
            });
            assert_eq!(setting(&desk, &rule, channels.clone()), channels);
            assert!(take().is_empty());
            report(&desk, Some(state));
            check_rows(&desk, enabled("tabs").then_some(tab), Some(row), true);
            let events = take();
            let mut sent = events.iter();
            let banner = if enabled("notifications") {
                let Some(Sent::Show(id, note)) = sent.next() else { panic!("missing {state} banner: {events:?}") };
                assert_eq!(note.summary, format!("Studio · {}", olo_kit::words::tr(title)));
                assert_eq!(note.body, "Sample task");
                assert_eq!(note.kind, kind);
                assert_eq!(note.shows, ["--focus-block", "local", "s", "task"]);
                assert_eq!(note.silent, !enabled("sound"));
                assert_eq!(note.cue, enabled("sound").then(|| (cue.to_owned(), 25)));
                Some(*id)
            } else {
                if enabled("sound") {
                    assert_eq!(sent.next(), Some(&Sent::Cue(cue.into(), 0.25)));
                }
                None
            };
            if enabled("dock_badge") {
                assert_eq!(sent.next(), Some(&Sent::Badge(1)));
            }
            assert_eq!(sent.next(), None, "{state} {output}");
            report(&desk, Some(state));
            assert!(take().is_empty(), "repeated {state} sent another signal");
            read(&desk);
            let mut expected: Vec<_> = banner.map(Sent::Close).into_iter().collect();
            if enabled("dock_badge") {
                expected.push(Sent::Badge(0));
            }
            assert_eq!(take(), expected);
            report(&desk, None);
        }
        // A mixed rule switches off first. A sound choice alone must not change the routes.
        let mixed = json!({"tabs":true,"notifications":true,"dock_badge":false,"sound":false,"sound_name":"tap"});
        assert_eq!(setting(&desk, &rule, json!({"tabs":true,"notifications":true,"sound_name":"tap"})), mixed);
        let mut chosen = mixed;
        chosen["sound_name"] = json!(sound);
        assert_eq!(setting(&desk, &rule, json!({"sound_name":sound})), chosen);
        for on in [false, true, false] {
            assert_eq!(setting(&desk, &rule, json!({})), json!({"tabs":on, "dock_badge":on, "notifications":on, "sound":on, "sound_name":sound}));
        }
    }
}

#[test]
fn master_switches_and_mute_leave_the_activity_row_independent() {
    let Some(desk) = fixture("master_switches_and_mute_leave_the_activity_row_independent") else { return };
    for visible in [false, true, false] {
        switch(&desk, "idle_in_activity", visible);
        check_rows(&desk, None, None, visible);
    }
    setting(&desk, "status_error", json!({"value":true,"sound_name":"warning"}));
    setting(&desk, "sound_volume", json!({"value":0.25}));
    for id in ["system_notifications", "tab_activity", "sounds", "dock_badge"] {
        switch(&desk, id, false);
    }
    assert!(take().is_empty());
    for enabled in [false, true] {
        setting(&desk, "status_error", json!({"notifications":enabled}));
        report(&desk, Some("error"));
        check_rows(&desk, None, Some("An agent stopped on an error here"), true);
        assert!(take().is_empty());
        if !enabled {
            read(&desk);
            report(&desk, None);
        }
    }
    switch(&desk, "dock_badge", true);
    assert_eq!(take(), [Sent::Badge(1)]);
    switch(&desk, "tab_activity", true);
    check_rows(&desk, Some("Error"), Some("An agent stopped on an error here"), true);
    read(&desk);
    assert_eq!(take(), [Sent::Badge(0)]);
    report(&desk, None);
    switch(&desk, "sounds", true);
    switch(&desk, "tab_activity", false);
    report(&desk, Some("error"));
    check_rows(&desk, None, Some("An agent stopped on an error here"), true);
    assert_eq!(take(), [Sent::Cue("dialog-warning".into(), 0.25), Sent::Badge(1)]);
    read(&desk);
    assert_eq!(take(), [Sent::Badge(0)]);
    report(&desk, None);
    switch(&desk, "system_notifications", true);
    assert_eq!(command(&desk, "client.tab.mute", json!({"window_id":"job","muted":true})), true);
    report(&desk, Some("error"));
    check_rows(&desk, None, Some("An agent stopped on an error here"), true);
    assert!(take().is_empty());
    report(&desk, None);
    assert_eq!(command(&desk, "client.tab.mute", json!({"window_id":"job","muted":false})), false);
    setting(&desk, "sound_volume", json!({"value":0.0}));
    report(&desk, Some("error"));
    let events = take();
    assert!(matches!(events.as_slice(), [Sent::Show(_, note), Sent::Badge(1)] if note.silent && note.cue.is_none()), "{events:?}");
}

#[test]
fn answering_a_waiting_task_can_send_a_different_sound_without_a_new_banner() {
    let Some(desk) = fixture("answering_a_waiting_task_can_send_a_different_sound_without_a_new_banner") else { return };
    switch(&desk, "sounds", true);
    switch(&desk, "system_notifications", true);
    setting(&desk, "sound_volume", json!({"value":0.50}));
    setting(&desk, "status_blocked", json!({"value":false, "notifications":true}));
    setting(&desk, "status_done", json!({"value":false, "sound":true, "sound_name":"success"}));
    report(&desk, Some("blocked"));
    let posted: NoteId = match take().as_slice() {
        [Sent::Show(id, note)] if note.silent => *id,
        events => panic!("expected one quiet question: {events:?}"),
    };
    let click = || NoteEvent::Action { id: posted, key: "default".into(), token: None };
    let target = Target::Pane(BlockKey { host_key: "local".into(), session_id: "s".into(), block_id: "task".into() });
    assert_eq!(app().attention.event(click()), Some((target, None)));
    report(&desk, Some("done"));
    let events = take();
    assert!(events.contains(&Sent::Close(posted)), "{events:?}");
    assert_eq!(app().attention.event(click()), None);
    assert!(events.contains(&Sent::Cue("complete".into(), 0.50)), "{events:?}");
    assert_eq!(events.len(), 2);
}
