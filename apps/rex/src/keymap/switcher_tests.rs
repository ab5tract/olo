use super::*;

fn session() -> SessionView {
    serde_json::from_value(serde_json::json!({
        "revision": 1, "label": "Build", "session_id": "s",
        "windows": [
            {"window_id":"w", "label":"Tools", "layers":[
                {"layer_id":"l", "kind":"tiled", "blocks":[
                    {"block_id":"b", "label":"Logs"},
                    {"block_id":"c", "label":"Logs"},
                    {"block_id":"stopped", "availability":{"state":"unavailable"}}
                ]}
            ]},
            {"window_id":"other"}
        ]
    }))
    .unwrap()
}

fn rows(scope: Scope) -> Vec<Row> {
    let view = session();
    let mut rows = Vec::new();
    for host in ["local", "shared"] {
        add_session(&mut rows, scope, host, host, &view, &view.label, |key| {
            Some(("Logs".into(), if key.block_id == "b" { "tail" } else { "watch" }.into(), (key.block_id == "c").then_some(AgentActivity::Working)))
        });
    }
    rows
}

#[test]
fn a_process_match_identifies_one_exact_host_session_tab_and_pane() {
    for provider in ["session.switch", "pane.go_to"] {
        let scope = Scope::new(provider, true).unwrap();
        assert_eq!(scope, Scope::Combined);
        let rows = rows(scope);
        assert_eq!(rows.len(), 10);
        let mut hits = rows.iter().filter(|r| r.matches("watch shared"));
        let address = &hits.next().unwrap().address;
        assert!(hits.next().is_none());
        assert_eq!(address.host, "shared");
        assert_eq!(address.session.as_deref(), Some("s"));
        assert_eq!(address.tab.as_deref(), Some("w"));
        assert_eq!(address.pane.as_deref(), Some("c"));
        let mut next = session();
        next.windows[0].layers[0].blocks.reverse();
        assert!(address.exists(&next));
        next.windows[0].window_id = "replacement".into();
        assert!(!address.exists(&next));
        assert!(!rows.iter().any(|r| r.matches("stopped")));
    }
}

#[test]
fn the_standard_switchers_keep_their_original_scope() {
    let sessions = rows(Scope::new("session.switch", false).unwrap());
    assert_eq!(sessions.len(), 2);
    assert!(sessions.iter().all(|r| r.address.pane.is_none()));
    let panes = rows(Scope::new("pane.go_to", false).unwrap());
    assert_eq!(panes.len(), 4);
    assert!(panes.iter().all(|r| r.address.pane.is_some() && !r.matches("watch")));
    for combined in [false, true] {
        assert_eq!(Scope::new("session.new.on_host", combined).unwrap(), Scope::Hosts);
        assert!(Scope::new("client.host.remove", combined).is_err());
    }
}

#[test]
fn a_filter_keeps_the_selected_target_as_earlier_matches_disappear() {
    assert_eq!(selected_after_filter(Some(7), &[1, 7, 10]), Some(1));
    assert_eq!(selected_after_filter(Some(7), &[7, 10]), Some(0));
    assert_eq!(selected_after_filter(Some(7), &[10]), Some(0));
    assert_eq!(selected_after_filter(Some(7), &[]), None);
}

#[test]
fn quick_switcher_sections_keep_tab_and_activity_addresses_distinct() {
    let rows = rows(Scope::Combined);
    let count = |section: Section| rows.iter().filter(|r| section.accepts(r)).count();
    assert_eq!(count(Section::Sessions), 2);
    assert_eq!(count(Section::Tabs), 4);
    assert_eq!(count(Section::Panes), 4);
    assert_eq!(count(Section::Activity), 2);
    let activity = rows.iter().find(|r| Section::Activity.accepts(r) && r.matches("watch shared")).unwrap();
    assert_eq!(activity.address.pane.as_deref(), Some("c"));
    let tab = rows.iter().find(|r| Section::Tabs.accepts(r) && r.matches("tools local")).unwrap();
    assert_eq!(tab.address.pane, None);
    assert!(tab.address.exists(&session()));
    let mut changed = session();
    changed.session_id = "different".into();
    assert!(!tab.address.exists(&changed));
    assert!(!activity.address.exists(&changed));
    changed.session_id = "s".into();
    changed.windows.remove(0);
    assert!(!tab.address.exists(&changed));
}

#[test]
fn control_digits_switch_sections_without_taking_command_or_composed_input() {
    for (key, section) in [("ctrl-1", Section::Sessions), ("ctrl-2", Section::Panes), ("ctrl-3", Section::Activity), ("ctrl-4", Section::Tabs), ("ctrl-0", Section::All)] {
        let mut event = KeyDownEvent { keystroke: olo_kit::Keystroke::parse(key).unwrap(), is_held: false };
        assert_eq!(Section::shortcut(&event, false), Some(section));
        assert_eq!(Section::shortcut(&event, true), None);
        event.keystroke.composing = true;
        assert_eq!(Section::shortcut(&event, false), None);
    }
}
