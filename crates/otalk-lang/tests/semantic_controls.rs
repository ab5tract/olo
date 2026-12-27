//! The editor gets the same controls, allowed values and window properties as the checker.
use otalk_lang::{Inputs, SourceIndex, SourceMap, bindings::Control, compile, guide};

fn index(app: &str) -> SourceIndex {
    let p = compile(Inputs { app, ..Default::default() }).unwrap_or_else(|e| panic!("{}", e.show()));
    p.validate().unwrap();
    assert!(p.needs.is_empty());
    SourceIndex::new(&p, &SourceMap::new("forms", "draft", &p.source, p.ends))
}

#[test]
fn completions_and_documentation_include_native_layout_choices() {
    let idx = index(r#"app Forms { view { Panel { Section { Text("Settings") } } } }"#);
    let views = guide::topic("views").unwrap();
    let types = guide::topic("types").unwrap();
    assert_eq!(Control::Title as u16, 18);
    for element in &otalk_lang::library::library().elements {
        let name = element.name.as_ref();
        let control = Control::lookup(name).unwrap();
        let op = guide::operations(name).into_iter().find(|op| op.name == name && op.result == "View").unwrap();
        assert!(views.contains(&op.signature), "{name}");
        assert!(idx.complete(name).iter().any(|s| s == name));
        assert_eq!(op.permission, None);
        assert_eq!(op.allowed_in, ["view"]);
        assert_eq!(op.arguments.len(), control.element().args.len());
        for arg in &op.arguments {
            assert_eq!(arg.required, element.required().contains(&arg.name.as_str()), "{name}.{}", arg.name);
            let expected: &[&str] = match arg.ty.as_str() {
                "ChoiceStyle" => &["auto", "segments", "menu"],
                "PaneKind" => &["list", "detail", "navigator", "document", "inspector"],
                "ButtonKind" => &["plain", "main", "back", "navigate", "destructive"],
                "Density" => &["compact", "regular", "relaxed"],
                "PaneBalance" => &["even", "leading", "trailing"],
                "LabelPosition" => &["auto", "above", "beside"],
                "ActionPosition" => &["start", "end", "spread"],
                "TextStyle" => &["body", "heading", "caption", "title", "figure"],
                _ => continue,
            };
            assert_eq!(arg.choices, expected);
            assert!(types.contains(&format!("enum {} ", arg.ty)));
            for case in expected {
                let key = format!("{}.{case}", arg.ty);
                assert!(idx.complete(&key).contains(&key));
            }
        }
    }
    for property in ["narrow", "short", "compact", "wide", "shallow", "roomy"] {
        let name = format!("window.{property}");
        let op = &guide::operations(&name)[0];
        assert_eq!(op.result, "Bool");
        assert_eq!(op.permission, None);
        assert!(op.arguments.is_empty());
        assert!(views.contains(&op.signature));
        assert!(idx.complete("window.").contains(&name));
    }
}

#[test]
fn local_names_still_resolve_to_the_apps_types() {
    let idx = index(
        r#"app Reading {
        state chapter = Section(title: "Day one")
        state density: Density = .light
        view { Panel(.regular) { Section(chapter.title) { Text("Page one") } } }
    }
    record Section { title: Text }
    enum Density { light, heavy }
    record PaneBalance { label: Text }"#,
    );
    assert!(idx.complete("PaneBalance.").is_empty());
    assert!(idx.complete("Density.reg").is_empty());
    assert_eq!(idx.complete("Density.l"), ["Density.light"]);
    assert_eq!(idx.complete("Density."), ["Density.all", "Density.heavy", "Density.light"]);
}

#[test]
fn a_label_names_direct_fields_and_editors_only() {
    for (body, message) in [
        (r#"Labeled { Field("") }"#, "also needs `label`"),
        (r#"Labeled(" ") { Editor("") }"#, "visible label"),
        (r#"Labeled("Name") { Row { Field("") } }"#, "needs a name"),
        (r#"Labeled("Name") { Field("") }; Editor("")"#, "needs a name"),
        (r#"Panel(density: .tiny) { Text("Page") }"#, "Density has no case"),
        (r#"Split(balance: .compact) { Text("Page") }"#, "PaneBalance has no case"),
        (r#"Text("Page", style: .regular)"#, "TextStyle has no case"),
    ] {
        let source = format!("app Forms {{ view {{ {body} }} }}");
        let error = compile(Inputs { app: &source, ..Default::default() }).unwrap_err().show();
        assert!(error.contains(message), "{source}\n{error}");
    }
}

#[test]
fn enum_completions_follow_the_apps_own_cases() {
    let app = r#"app Survey {
        state route: Route = Route.repeat("Heron")
        state sizes = Density.all
        view { Text("Birds") }
    }
    enum Route { all, open(index: Int), repeat(species: Text), remove }"#;
    let idx = index(app);
    assert_eq!(idx.complete("Route.re"), ["Route.remove", "Route.repeat"]);
    assert_eq!(idx.complete_at("app.otalk", app.find("Route.repeat").unwrap(), "Route.re"), idx.complete("Route.re"));
    assert_eq!(idx.complete("Route."), ["Route.all", "Route.open", "Route.remove", "Route.repeat"]);
    assert_eq!(idx.complete("Density.com"), ["Density.compact"]);
    assert_eq!(idx.complete("Density.a"), ["Density.all"]);
    assert!(idx.complete("Missing.re").is_empty());
}
