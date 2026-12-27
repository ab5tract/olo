use std::sync::Arc;

use otalk_check::{Fixture, Step, preview};
use otalk_lang::{Inputs, compile};
use otalk_runtime::Runtime;

fn replay(app: &str, steps: &[Step]) {
    let mut checks = String::from(r#"check keyboard "Follow the keyboard" {"#);
    for step in steps {
        checks.push_str(&match step {
            Step::Click { key } => format!("click({key:?})\n"),
            Step::Fill { key, text } => format!("fill({key:?}, with:{text:?})\n"),
            Step::Press { key } => format!("press({key:?})\n"),
            Step::Hold { key, millis } => format!("hold({key:?}, {millis}ms)\n"),
            Step::Expect { key, text } => format!("expect screen.text({key:?}) == {text:?}\n"),
            _ => unreachable!(),
        });
    }
    checks.push('}');
    let program = Arc::new(compile(Inputs { app, checks: &checks, ..Default::default() }).unwrap_or_else(|e| panic!("{}", e.show())));
    preview(program.clone(), &Fixture::default(), steps).unwrap();
    Runtime::new(program).unwrap().run_check(0).unwrap();
}

fn press(key: &str) -> Step {
    Step::Press { key: key.into() }
}

fn expect(key: &str, text: &str) -> Step {
    Step::Expect { key: key.into(), text: text.into() }
}

#[test]
fn controls_keep_their_own_space_and_enter_actions_on_repeated_renders() {
    replay(
        r#"app Decisions {
            state log = ""
            state enabled = false
            view { Column {
                Button("Add", press:()=>log+="a", double_press:()=>log+="b")
                Row(press:()=>log+="r", double_press:()=>log+="d") { Text("Project") }
                Switch(enabled, label:"On", change:v=>{ enabled=v; log+="s" })
                Button("Save", kind:.main, press:()=>log+="x")
                Text(log, id:"result")
            } }
        }"#,
        &[
            press("Tab"),
            press("Space"),
            press("Enter"),
            press("Tab"),
            press("Space"),
            Step::Hold { key: "Enter".into(), millis: 100 },
            press("Tab"),
            press("Space"),
            press("Shift+Tab"),
            press("Enter"),
            expect("result", "axrdsd"),
        ],
    );
}

fn counts(handlers: &str) -> String {
    r#"app Counts {
    state count = 4
    state valid = true
    state edits = 0
    state saved = 0
    state releases = 0
    HANDLERS
    view { Column {
        Stepper(count, from:1, to:999, id:"count", name:"Count", focus:true,
            edit:v=>{ edits += 1; valid = v != none; if let n = v { count = n } })
        Text("{count}/{edits}/{saved}/{releases}", id:"stored")
    } }
}"#
    .replace("HANDLERS", handlers)
}

fn fill(text: &str) -> Step {
    Step::Fill { key: "count".into(), text: text.into() }
}

#[test]
fn a_handled_shortcut_finishes_valid_spelling_and_keeps_an_invalid_count() {
    replay(
        &counts(
            r#"
            on key(k) { if k.ctrl && k.name == "s" && valid { saved = count } }
            on key_up(k) { if k.ctrl && k.name == "s" { releases += 1 } }
        "#,
        ),
        &[
            fill("009"),
            press("Alt+S"),
            expect("count", "009"),
            press("Ctrl+S"),
            expect("count", "9"),
            expect("stored", "9/1/9/1"),
            fill("1000"),
            press("Ctrl+S"),
            expect("count", "1000"),
            expect("stored", "9/2/9/2"),
        ],
    );
}

#[test]
fn a_shortcut_needs_a_key_listener_to_finish_count_spelling() {
    for handlers in ["", "on key_up(k) { releases += 1 }"] {
        replay(&counts(handlers), &[fill("009"), press("Ctrl+S"), expect("count", "009"), expect("stored", "9/1/0/0")]);
    }
    let unfocused = counts("on key_up(k) { releases += 1 }").replace(", focus:true", "");
    replay(&unfocused, &[press("Ctrl+S"), expect("stored", "4/0/0/1")]);
}

#[test]
fn tab_visits_a_grouped_breakdown_once_and_skips_count_and_menu_children() {
    replay(
        r#"app Stock {
            state chosen = "pins"
            state count = 2
            view { Column {
                Stepper(count, id:"packs", name:"Packs", from:1, to:99, focus:true, change:n=>count=n)
                Breakdown(["Pins", "Tape"], [8, 3], groups:["Hardware", "Supplies"],
                    unit:"", keys:["pins", "tape"], name:"Stock", selected_key:chosen, select_key:k=>chosen=k)
                CommandMenu("Tools") { Button("New", press:()=>chosen="new") }
                Button("Save", kind:.main, press:()=>chosen="saved")
                Text("{count} {chosen}", id:"status")
            } }
        }"#,
        &[
            press("Tab"),
            press("Down"),
            expect("status", "2 pins"),
            press("Tab"),
            press("Shift+Tab"),
            press("Enter"),
            expect("status", "2 tape"),
            press("Tab"),
            press("Tab"),
            press("Space"),
            expect("status", "2 saved"),
        ],
    );
}

#[test]
fn grouped_lists_keep_independent_cursors_when_focus_leaves_and_rows_move() {
    replay(
        r#"app Shelves {
            state a = "Pins"
            state b = "Ink"
            state sorted = false
            on key(k) { if k.name == "F2" { sorted = !sorted } }
            view { Column {
                let labels = if sorted { ["Tape","Pins","Pen"] } else { ["Pins","Pen","Tape"] }
                Breakdown(labels, [1,2,3], keys:labels, name:"Hardware", selected_key:a, select_key:k=>a=k)
                Breakdown(["Ink","Glue"], [1,2], keys:["Ink","Glue"], name:"Supplies", selected_key:b, select_key:k=>b=k)
                Text("{a}/{b}", id:"picked")
            } }
        }"#,
        &[
            press("Tab"),
            press("End"),
            press("Tab"),
            press("Down"),
            press("F2"),
            expect("picked", "Pins/Ink"),
            press("Shift+Tab"),
            press("Enter"),
            expect("picked", "Tape/Ink"),
            press("Tab"),
            press("Space"),
            expect("picked", "Tape/Glue"),
        ],
    );
}

#[test]
fn read_only_grouped_lists_scroll_without_selecting_and_leave_enter_to_the_window() {
    replay(
        r#"app Totals {
            state log = ""
            on key(k) { if k.name != "Tab" { log += k.name } }
            view { Column {
                Breakdown([], [], empty:"Empty")
                Breakdown(["Read"], [2])
                Breakdown(["A","B"], [1,2], unit:"bags", groups:["Top","Bottom"])
                Button("Finish", kind:.main, press:()=>log+="!")
                Text(log, id:"log")
            } }
        }"#,
        &[
            press("Tab"),
            press("Down"),
            press("Up"),
            press("PageDown"),
            press("PageUp"),
            press("Home"),
            press("End"),
            expect("log", ""),
            press("Enter"),
            expect("log", "Enter!"),
            press("Tab"),
            press("Space"),
            expect("log", "Enter!!"),
        ],
    );
}

#[test]
fn byte_lists_select_each_arrow_immediately_and_use_the_new_index_after_rendering() {
    replay(
        r#"app Sizes {
            state i = 0
            state changes = 0
            view { Column {
                Breakdown(["A","B"], [1,2], selected:i, select:n=>{ i=n; changes+=1 })
                Button("Done", kind:.main, press:()=>changes+=10)
                Text("{i}/{changes}", id:"result")
            } }
        }"#,
        &[
            press("Tab"),
            press("Down"),
            expect("result", "1/1"),
            press("Down"),
            expect("result", "1/2"),
            press("Ctrl+Up"),
            expect("result", "0/3"),
            press("End"),
            press("Home"),
            expect("result", "0/5"),
            press("Enter"),
            expect("result", "0/15"),
            press("Tab"),
            press("Shift+Tab"),
            press("Shift+Down"),
            expect("result", "1/16"),
        ],
    );
}

#[test]
fn polling_keys_also_registers_a_shortcut_listener() {
    let app = counts(r#"on every 50ms { if keys.down("s") { saved = count } }"#);
    replay(&app, &[fill("009"), press("Super+S"), expect("count", "9")]);
}

const WIDEN: &str = r#"app Survey {
    state count = 3
    state saved = 0
    state limit = 9
    state edits = 0
    state valid = false
    action save() { saved = count }
    on key(k) { if k.ctrl && k.name == "s" { save() } }
    view { Column {
        Stepper(count, id:"birds", name:"Birds", from:1, to:limit, enter:save,
            edit:n=>{ if let value=n { count=value; edits+=1; valid=true } })
        Button("Widen", id:"widen", press:()=>limit=99)
        Button("Save", id:"save", press:save)
        Text("{count}/{saved}/{edits}", id:"stored")
    } }
}"#;

fn widened(app: &str, action: Step, expected: &str) {
    replay(
        app,
        &[
            Step::Fill { key: "birds".into(), text: "12".into() },
            Step::Click { key: "widen".into() },
            Step::Click { key: "birds".into() },
            expect("stored", "3/0/0"),
            expect("birds", "12"),
            action,
            expect("stored", expected),
        ],
    );
}

#[test]
fn enter_commits_a_count_that_now_fits_before_the_field_action() {
    widened(WIDEN, press("Enter"), "12/12/1");
    widened(&WIDEN.replace(", enter:save", ""), press("Enter"), "12/0/1");
}

#[test]
fn save_commits_a_count_that_now_fits_before_clicking() {
    widened(WIDEN, Step::Click { key: "save".into() }, "12/12/1");
}

#[test]
fn save_includes_a_newly_hidden_edit_without_exposing_it_to_the_preview() {
    let app = WIDEN.replace("to:limit", "to:limit, hidden:limit>9");
    let mut steps = vec![Step::Fill { key: "birds".into(), text: "12".into() }, Step::Click { key: "widen".into() }];
    let program = Arc::new(compile(Inputs { app: &app, ..Default::default() }).unwrap());
    let result = preview(program.clone(), &Fixture::default(), &steps).unwrap();
    assert!(!result.view.walk().any(|n| n.key == "birds"));
    for step in [Step::Click { key: "birds".into() }, expect("birds", "12"), Step::Command { key: "birds".into(), action: "change".into(), args: vec![4.into()] }] {
        steps.push(step);
        assert!(preview(program.clone(), &Fixture::default(), &steps).is_err());
        steps.pop();
    }
    steps.extend([Step::Click { key: "save".into() }, expect("stored", "12/12/1")]);
    replay(&app, &steps);
}

#[test]
fn typing_in_another_field_does_not_submit_counts() {
    for kind in ["Field", "Editor"] {
        let app = WIDEN.replace("state edits", "state note = \"\"\n    state edits").replace("Text(", &format!("{kind}(note, id:\"note\", name:\"Note\", change:t=>note=t)\n        Text("));
        replay(
            &app,
            &[
                Step::Fill { key: "birds".into(), text: "12".into() },
                Step::Click { key: "widen".into() },
                Step::Fill { key: "note".into(), text: "x".into() },
                expect("stored", "3/0/0"),
                Step::Click { key: "save".into() },
                expect("stored", "12/12/1"),
            ],
        );
    }
}

#[test]
fn an_arrow_at_a_new_limit_still_commits_the_draft() {
    widened(&WIDEN.replace("limit=99", "limit=12"), press("Up"), "12/0/1");
    let lower = WIDEN.replace("from:1, to:limit", "from:20-limit, to:99").replace("limit = 9", "limit = 6").replace("limit=99", "limit=8").replace("count = 3", "count = 30");
    replay(&lower, &[Step::Fill { key: "birds".into(), text: "12".into() }, Step::Click { key: "widen".into() }, Step::Click { key: "birds".into() }, press("Down"), expect("stored", "12/0/1")]);
}

#[test]
fn tab_releases_use_the_field_that_had_focus_at_key_down() {
    let app = r#"app Entry {
        state releases = 0
        state note = ""
        on key_up(k) { if k.name == "Tab" { releases += 1 } }
        view { Column {
            Field(note,id:"note",name:"Note",focus:true,change:t=>note=t)
            Button("Save",press:()=>note="")
            Text("{releases}",id:"releases")
        } }
    }"#;
    replay(app, &[press("Tab"), expect("releases", "0"), press("Shift+Tab"), expect("releases", "1")]);
}

#[test]
fn tab_skips_a_disabled_breakdown_and_keeps_a_read_only_one() {
    let app = r#"app Scores {
        state saved = false
        view { Column {
            Breakdown(["A"], [1], unit:"bags", disabled:true)
            Breakdown(["B"], [1], unit:"bags")
            Button("Save",press:()=>saved=true)
            Text(if saved { "yes" } else { "no" },id:"result")
        } }
    }"#;
    replay(app, &[press("Tab"), press("Space"), expect("result", "no"), press("Tab"), press("Space"), expect("result", "yes")]);
}

#[test]
fn a_shortcut_commits_a_count_that_now_fits_before_the_key_listener() {
    widened(WIDEN, press("Ctrl+S"), "12/12/1");
}

#[test]
fn tab_and_step_buttons_leave_the_pending_edit_to_their_own_paths() {
    widened(WIDEN, press("Tab"), "3/0/0");
    widened(WIDEN, press("Up"), "13/0/1");
    widened(WIDEN, Step::Click { key: "birds/increase".into() }, "13/0/1");
}

#[test]
fn disable_or_replace_the_original_button_while_committing_a_count() {
    let save = r#"Button("Save", id:"save", press:save)"#;
    for replacement in [r#"Button("Save",id:"save",disabled:valid,press:save)"#, r#"if !valid { Button("Save",id:"save",press:save) } else { Button("Other",id:"save",press:()=>saved=99) }"#] {
        widened(&WIDEN.replace(save, replacement), Step::Click { key: "save".into() }, "12/0/1");
    }
}

#[test]
fn preview_commands_commit_count_edits_but_focus_and_blur_do_not() {
    let setup = [
        Step::Fill { key: "birds".into(), text: "12".into() },
        Step::Click { key: "widen".into() },
        press("Tab"),
        Step::Event { name: "blur".into(), args: vec![] },
        expect("stored", "3/0/0"),
        expect("birds", "12"),
    ];
    for (key, action, expected) in [("save", "press", "12/12/1"), ("birds", "enter", "12/12/1"), ("birds/increase", "press", "13/0/1")] {
        let mut steps = setup.to_vec();
        steps.push(Step::Command { key: key.into(), action: action.into(), args: vec![] });
        steps.push(expect("stored", expected));
        let program = Arc::new(compile(Inputs { app: WIDEN, ..Default::default() }).unwrap());
        preview(program, &Fixture::default(), &steps).unwrap();
    }
}

#[test]
fn a_count_that_already_matches_the_model_is_not_sent_twice() {
    let app = WIDEN.replace("()=>limit=99", "()=>{limit=99;count=12}");
    for (key, stored, text) in [("Enter", "12/12/0", "12"), ("Up", "13/0/1", "13")] {
        replay(
            &app,
            &[
                Step::Fill { key: "birds".into(), text: "012".into() },
                Step::Click { key: "widen".into() },
                Step::Click { key: "birds".into() },
                press(key),
                expect("stored", stored),
                expect("birds", text),
            ],
        );
    }
}

#[test]
fn widened_counts_wait_for_an_action_that_the_app_handles() {
    let app = WIDEN.lines().filter(|s| !s.contains("on key(")).collect::<Vec<_>>().join("\n");
    widened(&app, press("Ctrl+S"), "3/0/0");
}

#[test]
fn save_needs_every_pending_count_to_succeed_in_view_order() {
    let app = r#"app Counts {
        state a = 1
        state b = 2
        state limit = 9
        state marks = ""
        action save() { marks+="{a}/{b}" }
        on key(k) { if k.ctrl && k.name == "s" { save() } }
        on key_up(k) { if k.ctrl && k.name == "s" { marks+="r" } }
        view { Column {
            Stepper(a, id:"z", name:"Birds", from:1, to:limit, edit:n=>{if let value=n { a=value; marks+="a" }})
            Stepper(b, id:"y", name:"Nests", from:1, to:limit, disabled:DISABLED, edit:n=>{if let value=n { b=value; marks+="b" }})
            Button("Widen",id:"widen",press:()=>limit=99)
            Button("Save",id:"save",press:save)
            Text(marks,id:"stored")
        } }
    }"#;
    let save = || Step::Click { key: "save".into() };
    for (disabled, action, expected) in
        [("false", save(), "ab12/18"), ("false", press("Ctrl+S"), "ab12/18r"), ("a==12", save(), "a"), ("a==12", press("Ctrl+S"), "a"), ("a==12", Step::Hold { key: "Ctrl+S".into(), millis: 20 }, "a")]
    {
        replay(
            &app.replace("DISABLED", disabled),
            &[Step::Fill { key: "y".into(), text: "18".into() }, Step::Fill { key: "z".into(), text: "12".into() }, Step::Click { key: "widen".into() }, action, expect("stored", expected)],
        );
    }
}
