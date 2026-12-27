use std::sync::Arc;

use otalk_lang::{Inputs, compile};
use otalk_runtime::Runtime;

fn run(app: &str, steps: &str) {
    let checks = format!(r#"check keyboard "Follow the keyboard" {{ {steps} }}"#);
    let program = compile(Inputs { app, checks: &checks, ..Default::default() }).unwrap_or_else(|e| panic!("{}", e.show()));
    Runtime::new(Arc::new(program)).unwrap().run_check(0).unwrap();
}

#[test]
fn tab_moves_past_a_count_and_between_ordinary_fields() {
    run(
        r#"app Sightings {
            state count = 3
            state note = ""
            state place = ""
            view { Column {
                Stepper(count, from:1, to:999, name:"Birds", edit:n=>{if let v=n {count=v}})
                Field(note, name:"Note", change:t=>note=t)
                Field(place, name:"Place", change:t=>place=t)
            } }
        }"#,
        r#"
            fill("Birds", with:"004")
            press("Tab")
            press("Tab")
            type("Pier")
            expect screen.text("Place") == "Pier"
            expect screen.text("Note") == ""
            expect screen.text("Birds") == "4"
            press("Shift+Tab")
            type("Resting")
            expect screen.text("Note") == "Resting"
            fill("Birds", with:"1000")
            press("Tab", times:2)
            type(" 9")
            expect screen.text("Place") == "Pier 9"
            expect screen.text("Birds") == "1000"
        "#,
    );
}

#[test]
fn tab_and_shift_tab_skip_unavailable_controls_and_activate_once() {
    run(
        r#"app KeyTest {
            state count = 0
            state marked = false
            state note = ""
            state keys = 0
            on key(k) { if k.name == "Tab" { keys += 1 } }
            view { Column {
                Button("Add", id:"add", press:()=>count += 1)
                Button("Missing", away:true, press:()=>count += 10)
                Button("Disabled", disabled:true, press:()=>count += 20)
                Column(hidden:true) { Button("Private", press:()=>count += 30) }
                Row(id:"project", name:"Project",press:()=>count += 2){Text("Project")}
                Check(marked, label:"Marked",change:v=>marked=v)
                Field(note, name:"Name",change:v=>note=v)
                Button("Finish", press:()=>count += 4)
                Button("Launch",id:"launch",double_press:()=>count += 8)
                Text("{count}/{keys}",name:"Total")
            } }
        }"#,
        r#"
            press("Tab")
            hold("Space", 50ms)
            expect screen.text("Total") == "1/1"
            press("Tab")
            press("Enter")
            press("Tab")
            press("Space")
            expect screen.checked("Marked")
            press("Tab", times:2)
            press("Space")
            press("Shift+Tab")
            type("North")
            press("Space")
            type("Pier")
            expect screen.text("Name") == "North Pier"
            expect screen.text("Total") == "7/6"
            press("Tab", times:2)
            press("Space")
            expect screen.text("Total") == "15/8"
            press("Tab")
            press("Space")
            expect screen.text("Total") == "16/9"
        "#,
    );
}

#[test]
fn tab_tracks_the_same_control_after_insertion_and_honors_new_focus_requests() {
    run(
        r#"app Projects {
            state picked = ""
            state note = ""
            state editing = false
            view { Column {
                if picked != "" { Button("Earlier", press:()=>picked="wrong") }
                for title in ["Mint", "Sage"] {
                    Button(title, id:title, press:()=>picked=title)
                }
                Button("Edit", press:()=>editing=true)
                Field(note, name:"Note", focus:editing, change:t=>note=t)
                Text(picked, name:"Picked")
            } }
        }"#,
        r#"
            press("Tab")
            press("Space")
            expect screen.text("Picked") == "Mint"
            press("Tab")
            press("Space")
            expect screen.text("Picked") == "Sage"
            press("Tab")
            press("Space")
            type("A herb")
            expect screen.text("Note") == "A herb"
        "#,
    );
}

#[test]
fn repeated_tabs_follow_controls_the_key_handler_left_on_screen() {
    run(
        r#"app Projects {
            state visible = true
            state picked = ""
            on key(k) { if k.name == "Tab" { visible = false } }
            view { Column {
                Button("First", press:()=>picked="first")
                if visible { Button("Temporary", press:()=>picked="temporary") }
                Button("Last", id:"last", press:()=>picked="last")
                Text(picked,name:"Picked")
            } }
        }"#,
        r#"
            press("Tab",times:2)
            press("Space")
            expect screen.text("Picked") == "last"
        "#,
    );
}

#[test]
fn a_replacement_field_in_the_same_generated_position_does_not_inherit_focus() {
    run(
        r#"app Projects {
            state editing = true
            state picked = ""
            on key(k) { if k.ctrl && k.name == "m" { editing = false } }
            view { Column {
                if editing { Field("", name:"Draft", focus:true, change:v=>{}) }
                if !editing { Field("", name:"Search", change:v=>{}, enter:()=>picked="search") }
                Button("Launch", kind:.main, double_press:()=>picked+="launch")
                Text(picked,name:"Picked")
            } }
        }"#,
        r#"
            press("Ctrl+M")
            press("Enter")
            expect screen.text("Picked") == "launch"
            press("Shift+Tab")
            press("Space")
            expect screen.text("Picked") == "launchlaunch"
        "#,
    );
}
