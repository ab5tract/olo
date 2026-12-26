use otalk_lang::{Inputs, Problem, Span, compile};

fn audit(inside: &str, extra: &str) -> Result<(), Problem> {
    let base = r#"app Hours {
        needs clipboard because "Copy the selected project"
        on copy { copy(chosen) }
        keep draft = "user text" "An unfinished note"
        state chosen = "project"
        fn read() -> Text { draft }
        fn caption(text: Text = draft) -> Text { text }
        fn indirect(text: Text = read()) -> Text { text }
        fn through() -> Text { read() }
        action write() { chosen = "edited" }
        view summary(rows: List<Int>) {
            let local = through()
            Text(local)
"#;
    let tail = "\n        }\n        view { summary([120,75]) }\n}\n//// totals.otalk\n";
    let app = format!("{base}{inside}{tail}{extra}");
    let program = compile(Inputs { app: &app, ..Default::default() }).unwrap_or_else(|e| panic!("{}", e.show()));
    let inline = base.len()..base.len() + inside.len();
    let module = app.len() - extra.len()..app.len();
    program.audit_layers(|at: Span| {
        let offset = at.start as usize;
        if inline.contains(&offset) {
            Some("inline".to_string())
        } else if module.contains(&offset) {
            Some("totals".to_string())
        } else {
            None
        }
    })
}

#[test]
fn private_reads_and_writes_follow_named_helpers_and_closures() {
    for expr in ["draft", "chosen", "read()", "through()"] {
        let p = audit(&format!("Text({expr})"), "").unwrap_err();
        assert!(p.say.contains("private") && !p.say.contains("user text"));
        assert!(audit("", &format!("fn label() -> Text {{ {expr} }}")).is_err());
    }
    assert!(audit("Button(\"Edit\", press: write)", "").is_err());
    assert!(audit("Button(\"Edit\", press: () => write())", "").is_err());
    assert!(audit("Button(\"Edit\", press: () => chosen = \"edited\")", "").is_err());
}

#[test]
fn anchors_get_explicit_parameters_but_cannot_capture_surrounding_locals() {
    audit("Text(\"{rows.sum}\")", "").unwrap();
    assert!(audit("Text(local)", "").is_err());
    assert!(audit("Button(\"Copy\", press: () => copy(local))", "").is_err());
}

#[test]
fn a_layer_keeps_its_own_state_private() {
    let extra = "state group = \"project\"\nfn label() -> Text { group }";
    audit("Text(\"Entries\")", extra).unwrap();
    assert!(audit("Text(label())", extra).is_err());
}

#[test]
fn omitted_arguments_cannot_read_the_publishers_private_state() {
    for name in ["caption", "indirect"] {
        assert!(audit(&format!("Text({name}())"), "").unwrap_err().say.contains("private"));
        audit(&format!("Text({name}(\"Public\"))"), "").unwrap();
    }
}
