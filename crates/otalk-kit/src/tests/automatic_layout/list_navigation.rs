use super::*;

const JOBS: &str = r#"app Jobs {
    state selected = 1
    state pending = -1
    state draft = "Window seal"
    state reversed = false
    state shortcuts = 0
    state footer = 0

    fn position(i: Int) -> Int {
        if reversed && (i == 4 || i == 5) { 9 - i } else { i }
    }
    action choose(i: Int) {
        if !draft.is_empty { pending = i } else { selected = i }
    }
    on key(k) {
        if k.ctrl && k.name == "Down" { shortcuts += 1 }
    }
    view job(index: Int) {
        let i = position(index)
        if i == 0 || i == 2 {
            Text("Group {i}", style: .heading)
        } else {
            ListItem(id: "job-{i}", name: "Open {i}", disabled: i == 3,
                selected: i == selected, press: () => choose(i)) {
                Text("Job {i}")
            }
        }
    }
    view {
        Panel {
            INSERT_LIST
            Text("{selected}/{pending}/{shortcuts}/{footer}", name: "Events")
            Text(draft, name: "Draft")
            Button("Finish", press: () => footer += 1)
        }
        Commands("Jobs") {
            Button("Reorder", id: "reorder", press: () => reversed = true)
            Button("Discard", id: "discard", press: () => { selected = pending; pending = -1; draft = "" })
        }
    }
}"#;

#[test]
fn list_focus_follows_the_job_and_leaves_the_draft_alone_until_activation() {
    let _lint = Lint::new();
    for list in [r#"ItemList(id: "jobs") { for i in 0..<7 { job(i) } }"#, r#"Rows(7, height: 26, id: "jobs", bring: position(selected), row: i => job(i))"#] {
        let hub = open_source(&JOBS.replace("INSERT_LIST", list));
        let w = &hub.windows[&1];
        type_key(w, "tab");
        type_key(w, "down");
        type_key(w, "ctrl-down");
        assert_eq!(read(w, "Events"), "1/-1/1/0", "{list}");
        assert_eq!(part(&lint::nodes(w), "ListItem", "Open 1").selected, Some(true));
        press(w, "otalk:reorder");
        wait(w);
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "1/4/1/0", "{list}");
        assert_eq!(read(w, "Draft"), "Window seal");
        press(w, "otalk:discard");
        wait(w);
        assert_eq!(part(&lint::nodes(w), "ListItem", "Open 4").selected, Some(true));
        type_key(w, "home");
        type_key(w, "space");
        assert_eq!(read(w, "Events"), "1/-1/1/0");
        type_key(w, "end");
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "6/-1/1/0");
        type_key(w, "tab");
        type_key(w, "space");
        assert_eq!(read(w, "Events"), "6/-1/1/1");
        w.close();
    }
}

const LONG: &str = r#"app Rounds {
    state selected = 1
    state picks = 0
    state saves = 0
    view job(i: Int) {
        if i == 0 || i == 198 {
            Text("Group {i}", style: .heading)
        } else {
            ListItem(id: "job-{i}", name: "Open {i}", selected: i == selected, disabled: i == 199,
                press: () => { selected = i; picks += 1 }) {
                Text("Job {i}")
            }
        }
    }
    view {
        Panel {
            Rows(200, id: "jobs", name: "Jobs", height: 26, bring: selected, row: i => job(i))
            Text("{selected}/{picks}/{saves}", name: "Events")
            Button("Save", kind: .main, press: () => saves += 1)
        }
    }
}"#;

fn wait_for_job(w: &Native, key: &'static str) {
    lint::until_drawn(w, "the requested list row", move |w, _| w.picture.as_ref().is_some_and(|picture| picture.view.walk().any(|n| n.key == key)));
    wait(w);
}

#[test]
fn page_keys_move_by_visible_rows_and_end_skips_the_disabled_tail() {
    let _lint = Lint::new();
    for (width, height, scale) in [(330, 207, 1.), (360, 240, 1.25), (840, 560, 1.5), (360, 240, 1.75), (840, 560, 2.)] {
        let hub = open_source(LONG);
        let w = &hub.windows[&1];
        let nodes = room(w, width, height, scale);
        let well = named(&nodes, "Jobs");
        let rows = ((well.height - 2. * scroll_frame(scale)) / 26.).floor() as usize;
        let step = rows.saturating_sub(1).max(1);
        type_key(w, "tab");
        type_key(w, "pagedown");
        assert_eq!(read(w, "Events"), "1/0/0");
        type_key(w, "space");
        assert_eq!(read(w, "Events"), format!("{}/1/0", 1 + step));
        type_key(w, "pageup");
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "1/2/0");
        type_key(w, "end");
        assert_eq!(read(w, "Events"), "1/2/0");
        wait_for_job(w, "job-197");
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "197/3/0");
        type_key(w, "home");
        wait_for_job(w, "job-1");
        type_key(w, "space");
        assert_eq!(read(w, "Events"), "1/4/0");
        w.close();
    }
}

#[test]
fn return_during_a_missing_slice_cannot_open_another_job_or_save() {
    let _lint = Lint::new();
    let hub = open_source(LONG);
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "end");
    wait_for_job(w, "job-197");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "197/1/0");
    on(w, |w, cx| w.visible("jobs", 0..8, 0..1, cx));
    wait(w);
    assert!(!on(w, |w, _| w.picture.as_ref().unwrap().view.walk().any(|n| n.key == "job-197")));
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "197/1/0");
    w.close();
}

const MIXED: &str = r#"app Supplies {
    state opened = 0
    state reset = 0
    view {
        Panel {
            ItemList {
                ListItem(name: "Details", press: () => opened += 1) {
                    Text("Seal")
                    Button("Reset", press: () => reset += 1)
                }
            }
            Text("{opened}/{reset}", name: "Events")
        }
    }
}"#;

#[test]
fn an_embedded_button_keeps_its_tab_stop_and_its_own_space_key() {
    let _lint = Lint::new();
    let hub = open_source(MIXED);
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "tab");
    assert!(named(&lint::nodes(w), "Reset").focused);
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "0/1");
    w.close();
}

const ACTIONS: &str = r#"app Actions {
    state events = ""
    state removed = false
    view job(i: Int) {
        if i == 0 {
            ListItem(name: "First", id: "first", press: () => events += "a", double_press: () => events += "A") { Text("One") }
        } else if i == 1 {
            ListItem(name: "Hidden", hidden: true, press: () => events += "hidden") { Text("Private") }
        } else if i == 2 {
            ListItem(name: "Second", id: "second", press: () => events += "b", double_press: () => events += "B") { Text("Two") }
        } else {
            ListItem(name: "Third", id: "third", double_press: () => events += "C") { Text("Three") }
        }
    }
    view {
        Panel {
            INSERT_LIST
            Text("Seen {events}", name: "Events")
            Button("Save", kind: .main, press: () => events += "save")
        }
        Commands("Jobs") {
            Button("Remove all", id: "remove", press: () => removed = true)
        }
    }
}"#;

const ACTION_LISTS: [&str; 2] =
    [r#"ItemList(id: "jobs", name: "Jobs") { if !removed { for i in 0..<4 { job(i) } } }"#, r#"Rows(if removed { 0 } else { 4 }, height: 28, id: "jobs", name: "Jobs", row: i => job(i))"#];

#[test]
fn return_runs_both_actions_space_clicks_once_and_empty_lists_keep_return() {
    let _lint = Lint::new();
    for list in ACTION_LISTS {
        let hub = open_source(&ACTIONS.replace("INSERT_LIST", list));
        let w = &hub.windows[&1];
        type_key(w, "tab");
        let nodes = lint::nodes(w);
        let jobs = part(&nodes, "List", "Jobs");
        assert!(jobs.focused);
        assert_eq!((jobs.row, jobs.rows, jobs.busy), (Some(0), Some(4), false));
        assert_eq!(part(&nodes, "ListItem", "Second").row, Some(2));
        absent(&nodes, &["Hidden", "Private"]);
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "Seen aA");
        type_key(w, "space");
        assert_eq!(read(w, "Events"), "Seen aAa");
        type_key(w, "down");
        assert_eq!(part(&lint::nodes(w), "List", "Jobs").row, Some(2));
        type_key(w, "enter");
        type_key(w, "down");
        type_key(w, "space");
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "Seen aAabBCC");
        press(w, "otalk:remove");
        wait(w);
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "Seen aAabBCC");
        type_key(w, "tab");
        type_key(w, "space");
        assert_eq!(read(w, "Events"), "Seen aAabBCCsave");
        w.close();
    }
}

#[test]
fn a_double_click_needs_two_completed_clicks_on_the_same_key() {
    let _lint = Lint::new();
    let mixed = ACTIONS.replace(r#"Text("Three")"#, r#"Button("Reset", press: () => events = "")"#);
    let sources = ACTION_LISTS.into_iter().flat_map(|list| {
        let with_menu = list.replace(r#"id: "jobs""#, r#"id: "jobs", context: ["Clear"], choose: i => events = """#);
        [list, with_menu.as_str()].map(|list| [ACTIONS.replace("INSERT_LIST", list), mixed.replace("INSERT_LIST", list)]).into_iter().flatten()
    });
    for source in sources {
        let hub = open_source(&source);
        let w = &hub.windows[&1];
        let twice = |name| {
            let place = center(w, name);
            for down in [true, false] {
                on(w, move |_, cx| cx.headless_clicks(place, olo_kit::MouseButton::Left, down, Default::default(), 2)).recv_timeout(Duration::from_secs(5)).unwrap();
            }
            wait(w);
        };
        click_button(w, "First");
        twice("Second");
        assert_eq!(read(w, "Events"), "Seen ab");
        click_button(w, "First");
        twice("First");
        assert_eq!(read(w, "Events"), "Seen abaA");
        w.close();
    }
}

#[test]
fn changing_bring_alone_never_switches_the_active_job() {
    let _lint = Lint::new();
    let app = LONG
        .replace("Rows(200", "Rows(4")
        .replace("bring: selected", "bring: target")
        .replace("state selected = 1", "state selected = 2\n    state target = 0")
        .replace("view {", r#"view { Commands("Jobs") { Button("Reveal", id: "show", press: () => target = 3) }"#);
    let hub = open_source(&app);
    let w = &hub.windows[&1];
    type_key(w, "tab");
    press(w, "otalk:show");
    wait(w);
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "2/1/0");
    w.close();
}

#[test]
fn changing_the_row_under_a_held_pointer_never_opens_its_replacement() {
    let _lint = Lint::new();
    for list in [r#"ItemList(id: "jobs") { for i in 0..<7 { job(i) } }"#, r#"Rows(7, height: 26, id: "jobs", row: i => job(i))"#] {
        let hub = open_source(&JOBS.replace("INSERT_LIST", list));
        let w = &hub.windows[&1];
        let held = center(w, "Open 4");
        click_at(w, held, olo_kit::MouseButton::Left, true);
        press(w, "otalk:reorder");
        wait(w);
        assert_eq!(center(w, "Open 5"), held);
        click_at(w, held, olo_kit::MouseButton::Left, false);
        wait(w);
        assert_eq!(read(w, "Events"), "1/-1/0/0");
        click_button(w, "Open 5");
        assert_eq!(read(w, "Events"), "1/5/0/0");
        w.close();
    }
}

#[test]
fn return_first_reveals_the_cursor_after_manual_scrolling() {
    let _lint = Lint::new();
    let hub = open_source(LONG);
    let w = &hub.windows[&1];
    let nodes = room(w, 360, 240, 1.5);
    assert_eq!(part(&nodes, "Heading", "Group 0").row, Some(0));
    type_key(w, "tab");
    type_key(w, "down");
    let at = center(w, "Open 2");
    on(w, move |_, cx| cx.headless_wheel(at, olo_kit::point(px(0.), px(1040.)))).recv_timeout(Duration::from_secs(5)).unwrap();
    lint::until_drawn(w, "the scrolled list", |w, _| w.controls.offsets()["jobs"].1 < -260.);
    wait(w);
    type_key(w, "enter");
    wait_for_job(w, "job-2");
    assert_eq!(read(w, "Events"), "1/0/0");
    assert_eq!(part(&lint::nodes(w), "List", "Jobs").row, Some(2));
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "2/1/0");
    w.close();
}

#[test]
fn a_click_in_an_unpublished_slice_cannot_turn_into_an_activation() {
    let _lint = Lint::new();
    let hub = open_source(LONG);
    let w = &hub.windows[&1];
    let place = center(w, "Open 2");
    on(w, |w, cx| w.visible("jobs", 96..120, 0..1, cx));
    wait_for_job(w, "job-98");
    click_at(w, place, olo_kit::MouseButton::Left, true);
    wait_for_job(w, "job-2");
    click_at(w, place, olo_kit::MouseButton::Left, false);
    wait(w);
    assert_eq!(read(w, "Events"), "1/0/0");
    let nodes = lint::nodes(w);
    let jobs = part(&nodes, "List", "Jobs");
    assert_eq!((jobs.focused, jobs.row, jobs.busy), (true, Some(2), false));
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "2/1/0");
    w.close();
}

const LATE_INPUT: &str = r#"app Supplies {
    state opened = 0
    state reset = 0
    state saves = 0
    view item(i: Int) {
        if i >= 100 {
            ListItem { Button("Reset {i}", id: "reset-{i}", press: () => reset += 1) }
        } else {
            ListItem(name: "Job {i}", press: () => opened += 1) { Text("Job {i}") }
        }
    }
    view {
        Panel {
            Rows(200, height: 30, id: "jobs", name: "Jobs", row: i => item(i))
            Text("{opened}/{reset}/{saves}", name: "Events")
            Button("Save", kind: .main, press: () => saves += 1)
        }
    }
}"#;

#[test]
fn a_late_nested_control_keeps_return_in_the_list_until_focus_moves() {
    let _lint = Lint::new();
    let hub = open_source(LATE_INPUT);
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "end");
    wait_for_job(w, "reset-199");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "0/0/0");
    type_key(w, "tab");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "0/1/0");
    w.close();
}

const SHOPPING: &str = r#"app Groceries {
    state amount = 1
    state bought = false
    state opened = 0
    view {
        Panel {
            ItemList(name: "Shopping list") {
                ListItem(name: "Recipe",press: () => opened += 1) { Text("Recipe") }
                ListItem {
                    Check(bought, label: "Rice", change: value => bought = value)
                    Stepper(amount, name: "Bags", from: 1, to: 9, change: value => amount = value)
                }
            }
            Text("{opened}/{bought}/{amount}",name: "Events")
        }
    }
}"#;

#[test]
fn a_checkbox_and_stepper_retain_their_tab_order_and_keyboard_actions() {
    let _lint = Lint::new();
    let hub = open_source(SHOPPING);
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "tab");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "0/yes/1");
    type_key(w, "tab");
    type_key(w, "up");
    assert_eq!(read(w, "Events"), "0/yes/2");
    w.close();
}

const RETIRE: &str = r#"app Service {
    state moved = false
    state opened = 0
    view item(i: Int) {
        let label = if moved { "New {i}" } else { "Old {i}" }
        ListItem(name: label, id: "item-{i}", press: () => moved = true, double_press: () => opened += 1) {
            Text(label)
        }
    }
    view {
        Panel {
            INSERT_LIST
            Text("{moved}/{opened}", name: "Events")
        }
    }
}"#;

const RETIRE_LISTS: [&str; 3] = [r#"ItemList { if !moved { item(0) } }"#, r#"ItemList { item(0) }"#, r#"Rows(200, height: 28, bring: if moved { 199 } else { 0 }, id: "jobs", row: i => item(i))"#];

#[test]
fn the_first_action_of_return_can_remove_replace_or_scroll_away_the_item() {
    let _lint = Lint::new();
    for list in RETIRE_LISTS {
        let hub = open_source(&RETIRE.replace("INSERT_LIST", list));
        let w = &hub.windows[&1];
        type_key(w, "tab");
        type_key(w, "enter");
        if list.starts_with("Rows") {
            wait_for_job(w, "item-199");
            assert!(!on(w, |w, _| w.picture.as_ref().unwrap().view.walk().any(|n| n.key == "item-0")));
        }
        assert_eq!(read(w, "Events"), "yes/0", "{list}");
        w.close();
    }
}

#[test]
fn a_shorter_tile_keeps_a_visible_cursor_and_home_reveals_its_heading() {
    let _lint = Lint::new();
    for list in [r#"ItemList(id: "jobs", name: "Jobs") { for i in 0..<7 { job(i) } }"#, r#"Rows(7, height: 26, id: "jobs", name: "Jobs", row: i => job(i))"#] {
        let hub = open_source(&JOBS.replace("INSERT_LIST", list));
        let w = &hub.windows[&1];
        type_key(w, "tab");
        type_key(w, "end");
        let nodes = room(w, 330, 207, 1.5);
        assert_eq!(part(&nodes, "List", "Jobs").row, Some(6));
        assert_eq!(part(&nodes, "ListItem", "Open 6").selected, Some(false));
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "1/6/0/0");
        type_key(w, "home");
        let nodes = lint::nodes(w);
        assert_eq!(part(&nodes, "List", "Jobs").row, Some(1));
        assert_eq!(part(&nodes, "ListItem", "Open 1").row, Some(1));
        // Some jobs fill the short tile. With room for both rows,
        // Home should bring the heading and the whole job into view.
        room(w, 330, 230, 1.5);
        type_key(w, "end");
        type_key(w, "home");
        let nodes = lint::nodes(w);
        let heading = part(&nodes, "Heading", "Group 0");
        assert_eq!(heading.row, Some(0));
        let row = part(&nodes, "ListItem", "Open 1");
        assert!(heading.height >= 23. && row.height >= 25., "{heading:?} {row:?}");
        type_key(w, "up");
        assert_eq!(part(&lint::nodes(w), "List", "Jobs").row, Some(1));
        w.close();
    }
}

#[test]
fn tab_searches_an_inactive_page_without_activating_the_footer() {
    let _lint = Lint::new();
    let source = LONG.replace("i == 199", "i < 160").replace("bring: selected,", "");
    let hub = open_source(&source);
    let w = &hub.windows[&1];
    room(w, 360, 240, 1.5);
    assert!(!on(w, |w, _| w.picture.as_ref().unwrap().view.walk().any(|n| n.key == "job-160")));
    type_key(w, "tab");
    assert!(part(&lint::nodes(w), "List", "Jobs").focused);
    wait_for_job(w, "job-160");
    assert_eq!(part(&lint::nodes(w), "List", "Jobs").row, Some(160));
    assert_eq!(read(w, "Events"), "1/0/0");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "160/1/0");
    type_key(w, "tab");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "160/1/1");
    w.close();
}

#[test]
fn exhausting_an_inactive_list_never_sends_return_to_save() {
    let _lint = Lint::new();
    let hub = open_source(&LONG.replace("i == 199", "true"));
    let w = &hub.windows[&1];
    room(w, 360, 240, 1.5);
    type_key(w, "tab");
    type_key(w, "enter");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "1/0/0");
    type_key(w, "tab");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "1/0/1");
    w.close();
}

#[test]
fn reordering_across_pages_cannot_open_the_job_at_the_old_position() {
    let _lint = Lint::new();
    let app = JOBS.replace("i == 5", "i == 180").replace("9 - i", "184 - i").replace("INSERT_LIST", r#"Rows(240, height: 26, name: "Jobs", id: "jobs", bring: position(selected), row: i => job(i))"#);
    let hub = open_source(&app);
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "down");
    assert_eq!(part(&lint::nodes(w), "List", "Jobs").row, Some(4));
    press(w, "otalk:reorder");
    wait(w);
    type_key(w, "enter");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "1/-1/0/0");
    let nodes = lint::nodes(w);
    let jobs = part(&nodes, "List", "Jobs");
    assert!(jobs.focused && !jobs.busy);
    assert!(jobs.row.is_none());
    type_key(w, "down");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "1/5/0/0");
    w.close();
}

#[test]
fn return_keeps_both_row_actions_when_a_sibling_has_an_editor() {
    let _lint = Lint::new();
    let app = r#"app Pantry {
        state log = ""
        state remove = false
        view { Panel {
            ItemList {
                ListItem(id:"one", name:"Buy", press:()=>log+="a", double_press:()=>log+="d") { Text("Buy") }
                if !remove {
                    ListItem(id:"two", name:"Remove", press:()=>{ log+="r"; remove=true }, double_press:()=>log+="wrong") { Text("Remove") }
                }
                ListItem { Button("Reset", press:()=>log+="x") }
            }
            Text("Seen {log}", name:"Events")
        } }
    }"#;
    let hub = open_source(app);
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "space");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "Seen aad");
    type_key(w, "tab");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "Seen aadr");
    w.close();
}

const CHANGING_SIBLING: &str = r#"app Jobs {
    state log = ""
    view {
        Panel {
            ItemList(id: "jobs", name: "Jobs") {
                ListItem(id: "first", name: "First", press: () => log += "wrong") { Text("First") }
                ListItem(id: "second", name: "Second", press: () => log += "a", double_press: () => log += "d") { Text("Second") }
                if SHOW { ListItem { Button("Reset", press: () => log += "r") } }
            }
            Text("Seen {log}", name: "Events")
            Button("Save", kind: .main, press: () => log += "s")
        }
    }
}"#;

#[test]
fn return_follows_the_job_when_the_last_sibling_button_disappears() {
    let _lint = Lint::new();
    let hub = open_source(&CHANGING_SIBLING.replace("SHOW", "log.is_empty"));
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "tab");
    assert!(part(&lint::nodes(w), "ListItem", "Second").focused);
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "Seen ad");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "Seen adad");
    let nodes = lint::nodes(w);
    let jobs = part(&nodes, "List", "Jobs");
    assert!(jobs.focused && jobs.row == Some(1), "{jobs:?}");
    type_key(w, "tab");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "Seen adads");
    w.close();
}

#[test]
fn return_follows_the_job_when_a_sibling_gains_a_button() {
    let _lint = Lint::new();
    let hub = open_source(&CHANGING_SIBLING.replace("SHOW", "!log.is_empty"));
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "down");
    assert_eq!(part(&lint::nodes(w), "List", "Jobs").row, Some(1));
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "Seen ad");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "Seen adad");
    assert!(part(&lint::nodes(w), "ListItem", "Second").focused);
    type_key(w, "tab");
    assert!(named(&lint::nodes(w), "Reset").focused);
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "Seen adadr");
    w.close();
}

#[test]
fn a_replacement_list_cannot_take_the_previous_jobs_space_key() {
    let _lint = Lint::new();
    let app = r#"app Jobs {
        state log = ""
        view jobs() {
            JOBS
        }
        view {
            Panel {
                if log.is_empty { ItemList(id: "jobs") { jobs() } }
                else { ItemList(id: "REPLACEMENT") { jobs() } }
                Text("Seen {log}", name: "Events")
                Button("Save", kind: .main, press: () => log += "s")
            }
        }
    }"#;
    let simple = r#"ListItem(id: "job", name: "Job", press: () => log += "a") { Text("Job") }"#;
    let separate = r#"ListItem(id: "job", name: "Job", press: () => log += "a") { Text("Job") }
            ListItem { Button("Reset", press: () => log += "r") }"#;
    let embedded = r#"ListItem(id: "job", name: "Job", press: () => log += "a") {
                Text("Job")
                Button("Reset", press: () => log += "r")
            }"#;
    for jobs in [simple, separate, embedded] {
        let source = app.replace("JOBS", jobs);
        for key in ["another-list", "jobs"] {
            let hub = open_source(&source.replace("REPLACEMENT", key));
            let w = &hub.windows[&1];
            type_key(w, "tab");
            type_key(w, "enter");
            assert_eq!(read(w, "Events"), "Seen a");
            type_key(w, "space");
            assert_eq!(read(w, "Events"), "Seen a", "{key}");
            w.close();
        }
    }
}

#[test]
fn adding_a_button_after_a_click_or_command_keeps_the_second_job() {
    let _lint = Lint::new();
    let app = r#"app Jobs {
        state log = ""
        state show = false
        view {
            Panel {
                ItemList(id: "jobs", name: "Jobs") {
                    ListItem(id: "first", name: "First", press: () => log += "wrong") { Text("First") }
                    ListItem(id: "second", name: "Second", press: () => { log += "a"; show = true }, double_press: () => log += "d") { Text("Second") }
                    if show { ListItem { Button("Reset", press: () => log += "r") } }
                }
                Text("Seen {log}", name: "Events")
                Button("Save", kind: .main, press: () => log += "s")
            }
            Commands("Jobs") { Button("Show Reset", id: "show-reset", press: () => show = true) }
        }
    }"#;
    for click in [true, false] {
        let hub = open_source(app);
        let w = &hub.windows[&1];
        if click {
            click_button(w, "Second");
        } else {
            type_key(w, "tab");
            type_key(w, "down");
            press(w, "otalk:show-reset");
            wait(w);
        }
        assert!(part(&lint::nodes(w), "ListItem", "Second").focused);
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), if click { "Seen aad" } else { "Seen ad" });
        w.close();
    }
}

#[test]
fn a_count_committed_on_shift_tab_leaves_the_keyboard_on_the_job() {
    let _lint = Lint::new();
    let hub = open_source(
        r#"app Jobs {
            state count = 2
            state log = ""
            view {
                Panel {
                    ItemList(id: "jobs", name: "Jobs") {
                        ListItem(id: "first", name: "First", press: () => log += "wrong") { Text("First") }
                        ListItem(id: "second", name: "Second", press: () => log += "{count}") { Text("Second") }
                        if count == 2 {
                            ListItem { Stepper(count, name: "Bags", from: 1, to: 9, change: n => count = n) }
                        }
                    }
                    Text("{count}/{log}", name: "Events")
                    Button("Save", kind: .main, press: () => log += "s")
                }
            }
        }"#,
    );
    let w = &hub.windows[&1];
    for _ in 0..3 {
        type_key(w, "tab");
    }
    assert!(named(&lint::nodes(w), "Bags").focused);
    press(w, "select-all");
    on(w, |_, cx| cx.headless_text_input(TextInputEvent::Insert("9".into())));
    wait(w);
    assert_eq!(read(w, "Events"), "2/");
    type_key(w, "shift-tab");
    assert_eq!(read(w, "Events"), "9/");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "9/9");
    w.close();
}

#[test]
fn replacing_rows_or_changing_the_list_kind_retires_the_old_keyboard_cursor() {
    let _lint = Lint::new();
    let app = r#"app Jobs {
        state log = ""
        view job() {
            ListItem(id: "job", name: "Open", press: () => log += "a") { Text("Job") }
        }
        view {
            Panel {
                if log.is_empty { BEFORE } else { AFTER }
                Text("Seen {log}", name: "Events")
                Button("Save", kind: .main, press: () => log += "s")
            }
        }
    }"#;
    let list = r#"ItemList(id: "jobs") { job() }"#;
    let rows = r#"Rows(1, height: 26, id: "jobs", row: i => job())"#;
    for (before, after) in [(rows, rows), (list, rows), (rows, list)] {
        let hub = open_source(&app.replace("BEFORE", before).replace("AFTER", after));
        let w = &hub.windows[&1];
        type_key(w, "tab");
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "Seen a");
        type_key(w, "space");
        assert_eq!(read(w, "Events"), "Seen a", "{before} to {after}");
        type_key(w, "tab");
        type_key(w, "space");
        assert_eq!(read(w, "Events"), "Seen aa");
        w.close();
    }
}

#[test]
fn plain_panel_rows_keep_the_default_ring_clear_and_explicit_gaps_unchanged() {
    let _lint = Lint::new();
    let hub = open_source(
        r#"app Rounds {
            state selected = 1
            view { Panel {
                Row {
                    Button("Save", id: "save", kind: .main, press: () => selected = 1)
                    Button("Go to 160", id: "jump", press: () => selected = 160)
                    Button("Repairs", kind: .plain, disabled: selected == 160, press: () => selected = 2)
                }
                Row(gap: 0) { Button("One"); Button("Two") }
                Row { Button("Small"); Button("Custom", width: 86); Button("Large") }
                Column { Row { Button("Left"); Button("Right") } }
            } }
        }"#,
    );
    let w = &hub.windows[&1];
    for scale in SCALES {
        for (width, height, gap) in [(440, 360, m::STACK), (320, 560, m::SPACING), (330, 207, m::TIGHT)] {
            let nodes = room(w, width, height, scale);
            let space = |left, next| named(&nodes, next).x - right(named(&nodes, left));
            near(space("Save", "Go to 160") - DEFAULT_RING, gap, "outside the default ring");
            near(space("Go to 160", "Repairs"), gap, "between regular buttons");
            inside(named(&nodes, "Repairs"), width, height);
            for (left, next) in [("One", "Two"), ("Small", "Custom"), ("Custom", "Large"), ("Left", "Right")] {
                near(space(left, next), 0., "explicit or nested layout");
            }
        }
    }
    w.close();
}

#[test]
fn rows_with_an_editor_keep_their_text_and_button_clear_of_the_well() {
    let _lint = Lint::new();
    let hub = open_source(
        r#"app Station {
            state resets = 0
            view job(i: Int) {
                if i == 2 {
                    ListItem { Button("Reset", press: () => resets += 1) }
                } else {
                    ListItem(id:"job-{i}", name:"Open {i}", press:()=>resets=i) { Text("Station {i}") }
                }
            }
            view { Panel {
                Rows(3, height: 34, id:"route", name:"Repairs", row:i=>job(i))
                Text("Reset {resets}")
            } }
        }"#,
    );
    let w = &hub.windows[&1];
    for scale in SCALES {
        let nodes = room(w, 360, 320, scale);
        let list = part(&nodes, "List", "Repairs");
        let first = part(&nodes, "ListItem", "Open 0");
        let reset = part(&nodes, "Button", "Reset");
        near(first.x - list.x, m::CELL_INSET + scroll_frame(scale), "label inset from the list");
        near(reset.x, first.x, "button under the first job");
        near(part(&nodes, "ListItem", "Open 1").y - first.y, 34., "the app's fixed pitch");
        assert!(right(reset) <= right(list) - SCROLL_BAR - m::CELL_INSET);
    }
    w.close();
}

#[test]
fn return_stops_if_the_first_press_failed() {
    let _lint = Lint::new();
    let hub = open_source(
        r#"app Jobs {
            state zero = 0
            state opened = 0
            view { Panel {
                ItemList {
                    ListItem(id: "only", name: "Only", press: () => zero = 1 / zero, double_press: () => opened += 1) { Text("Only") }
                }
                Text("{opened}", name: "Events")
            } }
        }"#,
    );
    let w = &hub.windows[&1];
    type_key(w, "tab");
    on(w, |_, cx| cx.headless_key("enter")).recv_timeout(Duration::from_secs(5)).unwrap();
    lint::until_drawn(w, "both halves of Return", |w, _| w.running.is_none() && w.queue.is_empty());
    let (opened, error) = on(w, |w, _| (w.picture.as_ref().unwrap().state["opened"].clone(), w.error.clone()));
    assert_eq!(opened, 0);
    assert!(error.is_some());
    w.close();
}

#[test]
fn an_inactive_parent_skips_the_whole_list_on_tab() {
    let _lint = Lint::new();
    let source = LONG.replace("Rows(200", "Column(disabled: true) { Rows(200").replace("job(i))", "job(i)) }");
    let hub = open_source(&source);
    let w = &hub.windows[&1];
    room(w, 360, 240, 1.5);
    type_key(w, "tab");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "1/0/1");
    w.close();
}

#[test]
fn tab_starts_at_bring_even_after_a_refresh_delivers_a_disabled_job() {
    let _lint = Lint::new();
    for (disabled, expected) in [("i == 200", 201), ("i >= 200", 199), ("i > 120", 120)] {
        let source = LONG.replace("Rows(200", "Rows(240").replace("selected: i == selected,", "").replace("bring: selected", "bring: 200").replace("i == 199", disabled);
        let hub = open_source(&source);
        let w = &hub.windows[&1];
        room(w, 360, 240, 1.5);
        on(w, |w, cx| w.visible("jobs", 192..216, 0..1, cx));
        wait(w);
        on(w, |w, cx| w.enqueue(Task::Refresh, None, cx));
        wait(w);
        type_key(w, "tab");
        lint::until_drawn(w, "the search past the disabled job", |w, cx| {
            w.running.is_none() && w.queue.is_empty() && cx.agent_nodes().iter().any(|n| n.name.as_ref().is_some_and(|name| name.as_ref() == "Jobs") && n.focused && !n.busy)
        });
        let nodes = lint::drawn(w, |cx| olo_kit::agent::tree(cx).nodes);
        let jobs = part(&nodes, "List", "Jobs");
        assert_eq!(jobs.row, Some(expected), "{disabled}: {jobs:?}");
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), format!("{expected}/1/0"));
        w.close();
    }
}

#[test]
fn return_stops_if_the_job_itself_gains_a_control_in_a_mixed_list() {
    let _lint = Lint::new();
    let source = CHANGING_SIBLING.replace("SHOW", "true").replace(r#"Text("Second")"#, r#"Text("Second"); if !log.is_empty { Button("Confirm", press: () => log += "c") }"#);
    let hub = open_source(&source);
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "tab");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "Seen a");
    w.close();
}

#[test]
fn a_fully_loaded_rows_list_can_gain_and_lose_a_sibling_button() {
    let _lint = Lint::new();
    let hub = open_source(
        r#"app Jobs {
            state log = ""
            state reset = false
            view job(i: Int) {
                if i == 0 { ListItem(press: () => log += "wrong") { Text("First") } }
                if i == 1 {
                    ListItem(id: "second", name: "Second", press: () => { log += "a"; reset = !reset }, double_press: () => log += "d") { Text("Second") }
                }
                if i == 2 {
                    if reset { ListItem { Button("Reset", press: () => log += "r") } } else { Text("Tools") }
                }
            }
            view { Panel {
                Rows(3, height: 34, name: "Jobs", id: "jobs", row: i => job(i))
                Text("Seen {log}", name: "Events")
                Button("Save", kind: .main, press: () => log += "s")
            } }
        }"#,
    );
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "down");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "Seen ad");
    type_key(w, "enter");
    assert_eq!(read(w, "Events"), "Seen adad");
    assert_eq!(part(&lint::nodes(w), "List", "Jobs").row, Some(1));
    w.close();
}

#[test]
fn a_child_button_never_opens_the_containing_job_on_return() {
    let _lint = Lint::new();
    for kind in ["ListItem", "Row"] {
        let hub = open_source(&MIXED.replace("ListItem(", &format!("{kind}(")));
        let w = &hub.windows[&1];
        type_key(w, "tab");
        type_key(w, "tab");
        assert!(named(&lint::nodes(w), "Reset").focused);
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "0/0");
        type_key(w, "space");
        assert_eq!(read(w, "Events"), "0/1");
        w.close();
    }
}

#[test]
fn mixed_rows_never_give_a_held_click_or_space_to_a_replacement() {
    let _lint = Lint::new();
    let source = r#"app Jobs {
        state log = ""
        state label = "Open A"
        view job(i: Int) {
            if i == 0 {
                ListItem(name: label, press: () => log += label) { Text("Details") }
            } else {
                ListItem { Button("Reset", press: () => log += "r") }
            }
        }
        view {
            Panel {
                Rows(2, height: 34, name: "Jobs", id: "jobs", row: i => job(i))
                Text("Seen {log}", name: "Events")
            }
            Commands("Jobs") { Button("Switch", id: "swap", press: () => label = "Open B") }
        }
    }"#;
    let menu = source.replace(r#"id: "jobs""#, r#"id: "jobs", context: ["Clear"], choose: i => log = """#).replace(r#"Button("Reset", press: () => log += "r")"#, r#"Text("Details")"#);
    for (mouse, context) in [(false, false), (true, false), (true, true), (false, true)] {
        let hub = open_source(if context { &menu } else { source });
        let w = &hub.windows[&1];
        let at = center(w, "Open A");
        if mouse {
            click_at(w, at, olo_kit::MouseButton::Left, true);
        } else {
            if context {
                type_key(w, "tab");
            }
            type_key(w, "tab");
            assert!(named(&lint::nodes(w), "Open A").focused);
        }
        press(w, "otalk:swap");
        wait(w);
        if mouse {
            click_at(w, at, olo_kit::MouseButton::Left, false);
            wait(w);
        } else {
            type_key(w, "space");
        }
        assert_eq!(read(w, "Events").trim(), "Seen", "mouse={mouse}");
        click_button(w, "Open B");
        assert_eq!(read(w, "Events"), "Seen Open B");
        w.close();
    }
}

#[test]
fn leaving_a_list_that_disabled_itself_preserves_tab_order() {
    let _lint = Lint::new();
    for (key, expected) in [("tab", "on"), ("shift-tab", "ob")] {
        let hub = open_source(
            r#"app Jobs {
            state locked = false
            state log = ""
            view { Panel {
                Button("Back", press: () => log += "b")
                ItemList(disabled: locked, name: "Orders", id: "jobs") {
                    ListItem(press: () => { log += "o"; locked = true }) { Text("Order") }
                }
                Button("Next", kind: .main, press: () => log += "n")
                Text(log, name: "Events")
            } }
        }"#,
        );
        let w = &hub.windows[&1];
        type_key(w, "tab");
        type_key(w, "tab");
        type_key(w, "space");
        type_key(w, "enter");
        assert_eq!(read(w, "Events"), "o");
        type_key(w, key);
        type_key(w, "space");
        assert_eq!(read(w, "Events"), expected);
        w.close();
    }
}

#[test]
fn tab_prefers_the_selected_job_over_the_scrolled_position() {
    let _lint = Lint::new();
    let hub = open_source(&LONG.replace("Rows(200", "Rows(4").replace("bring: selected", "bring: 2"));
    let w = &hub.windows[&1];
    type_key(w, "tab");
    type_key(w, "space");
    assert_eq!(read(w, "Events"), "1/1/0");
    w.close();
}

#[test]
fn a_click_inside_a_date_or_a_drag_between_cells_leaves_the_row_alone() {
    let _lint = Lint::new();
    for row in ["ListItem", "Row"] {
        let source = r#"app Jobs {
            state opens = 0
            state day: Date? = date(2028, 1, 31)
            view { Panel {
                ItemList {
                    ROW(name: "Edit", press: () => opens += 1) {
                        DatePicker(day, name: "Visit", width: 180, change: d => day = d)
                    }
                    ROW(name: "Browse", press: () => opens += 10) {
                        ToggleMatrix(["Ana"], ["Monday", "Tuesday"], [[false, true]], width: 320, height: 72, change: (r,c,on) => opens += 100)
                    }
                }
                Text("{opens}", name: "Opens")
            } }
        }"#
        .replace("ROW(", &format!("{row}("));
        let hub = open_source(&source);
        let w = &hub.windows[&1];
        room(w, 840, 560, 1.);
        click_button(w, "Visit");
        let field = read(w, "Opens");
        let from = center(w, "Ana, Monday");
        let to = center(w, "Ana, Tuesday");
        click_at(w, from, olo_kit::MouseButton::Left, true);
        click_at(w, to, olo_kit::MouseButton::Left, false);
        wait(w);
        assert_eq!((field, read(w, "Opens")), ("0".into(), "0".into()), "{row}");
        for at in [center(w, "Visit"), from] {
            let blank = olo_kit::point(px(500.), at.y);
            for (start, end) in [(at, blank), (blank, at)] {
                click_at(w, start, olo_kit::MouseButton::Left, true);
                click_at(w, end, olo_kit::MouseButton::Left, false);
                wait(w);
                assert_eq!(read(w, "Opens"), "0", "{row} from {start:?} to {end:?}");
            }
        }
        for at in [center(w, "Visit"), from] {
            for down in [true, false] {
                click_at(w, olo_kit::point(px(500.), at.y), olo_kit::MouseButton::Left, down);
            }
        }
        wait(w);
        assert_eq!(read(w, "Opens"), "11", "{row}");
        w.close();
        let disabled = open_source(&source.replace("change:", "disabled:true, change:"));
        let w = &disabled.windows[&1];
        let nodes = room(w, 840, 560, 1.);
        for name in ["Visit", "Ana, Monday"] {
            let n = named(&nodes, name);
            let inside = olo_kit::point(px(n.x + n.width / 2.), px(n.y + n.height / 2.));
            click_at(w, inside, olo_kit::MouseButton::Left, true);
            click_at(w, olo_kit::point(px(500.), inside.y), olo_kit::MouseButton::Left, false);
        }
        wait(w);
        assert_eq!(read(w, "Opens"), "0", "disabled inputs in {row}");
        w.close();
    }
}

#[test]
fn return_in_a_row_control_reaches_the_default_button() {
    let _lint = Lint::new();
    let app = r#"app Jobs {
        state log = ""
        state day: Date? = date(2028, 1, 31)
        view { Panel {
            ItemList {
                ROW(id:"job",name:"Open",press:()=>log+="a") { CONTROL }
            }
            Button("Save",kind:.main,press:()=>log+="s")
            Text("Seen {log}",name:"Events",id:"events")
        } }
    }"#;
    for row in ["ListItem", "Row"] {
        let app = app.replace("ROW", row);
        for control in [r#"DatePicker(day,name:"Visit",width:220,change:d=>day=d)"#, r#"ToggleMatrix(["Morning"],["Open"],[[true]],width:220,height:96)"#] {
            let hub = open_source(&app.replace("CONTROL", control));
            let w = &hub.windows[&1];
            type_key(w, "tab");
            type_key(w, "enter");
            assert_eq!(read(w, "Events"), "Seen a");
            type_key(w, "tab");
            type_key(w, "enter");
            assert_eq!(read(w, "Events"), "Seen as");
            type_key(w, "shift-tab");
            type_key(w, "space");
            assert_eq!(read(w, "Events"), "Seen asa");
            w.close();
        }
    }
}
