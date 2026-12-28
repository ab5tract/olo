use super::*;
use crate::ui::preferences::book::{Item, Section};
use olo_kit::{lint, words};

const SPACING: &str = "client.setting.terminal.advanced_fonts.character_spacing";
const SIZE: &str = "client.setting.terminal.typography.size";
const FILL: &str = "client.setting.interface.tab_behavior.fill";

fn fixture() -> Book {
    let mut sizing = Section { id: "sizing".into(), title: "Sizing".into(), items: Vec::new() };
    let mut other = Section { id: "other".into(), title: "Other".into(), items: Vec::new() };
    for s in SETTINGS.iter().rev() {
        let editor = match s.kind {
            Kind::Switch(_) => Editor::Switch,
            Kind::Choice(..) => Editor::Choice,
            Kind::Number(..) => Editor::Slider,
            Kind::Text(_) if s.group == "Themes" => Editor::Palette,
            Kind::Text(_) => Editor::Text,
            Kind::Status(_) => Editor::Channels,
        };
        let section = if [SPACING, SIZE].contains(&s.id) { &mut sizing } else { &mut other };
        section.items.push(Item { id: s.id.into(), label: s.title.into(), editor });
    }
    Book { title: "Fixture".into(), search: "all".into(), sections: vec![other, sizing] }
}

#[test]
fn search_leaves_room_for_the_selected_row_and_its_editor() {
    let test = "ui::preferences::panel::tests::search_leaves_room_for_the_selected_row_and_its_editor";
    if !crate::ui::client_tests::isolated(test, false) {
        return;
    }
    let _lint = lint::Lint::new();
    let layout = Arc::new(Layout::new(fixture()).unwrap());
    let spec = options(&layout);
    assert_eq!(spec.keep_size.as_ref().map(|s| s.as_str()), Some("rex-client-preferences"));
    for (width, height) in [spec.size, spec.min_size.unwrap()] {
        let layout = layout.clone();
        let window = olo_kit::open_window(WindowOptions::new("Preferences", width, height), move |cx| Panel::new(layout, None, cx));
        let nodes = || lint::drawn(&window, |cx| agent::tree(cx).nodes);
        let key = |key: &'static str| lint::drawn(&window, move |cx| cx.headless_key(key)).recv_timeout(Duration::from_secs(5)).unwrap();
        for setting in SETTINGS {
            let id = setting.id;
            let (role, label) = match setting.kind {
                Kind::Choice(..) => ("ComboBox", setting.title),
                Kind::Status(_) => ("ComboBox", "Alert sound"),
                Kind::Text(_) => ("TextInput", setting.title),
                Kind::Switch(_) => ("CheckBox", setting.title),
                Kind::Number(..) => ("Slider", setting.title),
            };
            lint::drawn(&window, move |cx| {
                cx.update_main_view(|v: &mut Panel, cx| {
                    v.search.focus(cx);
                    v.search.update(cx, |f, cx| f.replace_all(id, cx));
                })
                .unwrap();
            });
            let controls = nodes();
            let find = |role: &str, label: &'static str| {
                controls
                    .iter()
                    .find(|n| n.role == role && n.name.as_deref() == Some(words::tr(label)) && !n.offscreen)
                    .unwrap_or_else(|| panic!("Missing {label} at {width} × {height} for {id}: {controls:?}"))
            };
            let search = find("TextInput", "Find a setting");
            let row = controls.iter().find(|n| n.role == "Row" && n.selected == Some(true) && !n.offscreen).unwrap();
            let editor = find(role, label);
            assert!(editor.enabled, "{id} has no enabled editor");
            if setting.group == "Themes" && matches!(setting.kind, Kind::Text(_)) {
                find("Button", "Import Theme…");
            }
            assert_eq!(search.height, m::CONTROL_HEIGHT);
            assert!(search.y + search.height <= row.y && row.y + row.height <= editor.y, "{id}: {controls:?}");
            assert!(editor.width > 0. && editor.height > 0., "{id} has a collapsed editor");
            assert!(find("Button", "Revert").y >= editor.y + editor.height);
            find("ComboBox", "Section");
            find("ComboBox", "Scope");
            if id == SIZE || id == SPACING {
                if id == SPACING {
                    assert_eq!(editor.height, m::CONTROL_HEIGHT);
                    assert_eq!(editor.value.as_deref(), Some("0"));
                }
                key("enter");
                key("tab");
                assert!(nodes().iter().any(|n| n.role == role && n.name.as_deref() == Some(words::tr(label)) && n.focused));
            }
        }
        window.close();
    }
}

#[test]
fn defaults_and_revert_use_the_whole_group_even_with_one_search_result() {
    let layout = Layout::new(fixture()).unwrap();
    let selected = layout.matches(None, SPACING)[0];
    let font = "client.setting.terminal.typography.font";
    let mut model = SettingsModel::from_native(&Settings::default());
    model.apply(SIZE, &json!({"value":16})).unwrap();
    model.begin_edit();
    model.apply(FILL, &json!({"value":true})).unwrap();
    model.apply(font, &json!({"value":"Mono"})).unwrap();
    assert_eq!(Scope::Setting.enabled(&layout, selected, &model), (false, false));
    assert_eq!(Scope::Group.enabled(&layout, selected, &model), (true, false));
    assert_eq!(Scope::All.enabled(&layout, selected, &model), (true, true));
    let reset = |model: &mut SettingsModel, revert: bool, scope: Scope| {
        scope.edit(&layout, selected, revert)(model).unwrap();
    };
    reset(&mut model, false, Scope::Group);
    assert_eq!(Scope::Group.enabled(&layout, selected, &model), (false, true));
    assert_eq!(model.value(FILL), true);
    assert_eq!(model.value(font), "Mono");
    reset(&mut model, true, Scope::Group);
    assert_eq!(model.value(SIZE).as_f64(), Some(16.));
    assert_eq!(model.value(FILL), true);
    reset(&mut model, false, Scope::All);
    assert_eq!(Scope::All.enabled(&layout, selected, &model), (false, true));
    reset(&mut model, true, Scope::All);
    assert_eq!(model.value(SIZE).as_f64(), Some(16.));
    assert_eq!(model.value(FILL), false);
    assert_eq!(Scope::All.enabled(&layout, selected, &model), (true, false));
}

#[test]
fn importing_a_theme_reveals_the_matching_palette_and_preserves_the_other() {
    let mut model = SettingsModel::from_native(&Settings::default());
    let dark = "client.setting.themes.dark.palette";
    let light = "client.setting.themes.light.palette";
    let dir = tempfile::tempdir().unwrap();
    for (name, color, id) in [("Day", "#ffffff", light), ("Night", "#111111", dark)] {
        let file = dir.path().join(name);
        std::fs::write(&file, format!("background = {color}\nforeground = #555555")).unwrap();
        let (effect, changed) = theme_edit(file)(&mut model).unwrap();
        assert_eq!(effect, Effect::Palette);
        assert_eq!(changed, id);
    }
    assert_eq!(model.value(light), "Day");
    assert_eq!(model.value(dark), "Night");
}

#[test]
fn searching_by_public_id_selects_the_corresponding_setting_first() {
    let layout = Layout::new(fixture()).unwrap();
    assert_eq!(layout.entries.len(), 88);
    for item in SETTINGS {
        let found = layout.matches(None, item.id);
        assert_eq!(found.len(), 1, "{}", item.id);
        assert_eq!(layout.item(found[0]).id, item.id);
    }
}

#[test]
fn the_book_rejects_unbound_rows_and_incompatible_editors() {
    let original = fixture();
    original.validate().unwrap();
    assert!(Editor::try_from("shell").is_err());
    for editor in ["text", "slider", "switch", "channels", "choice", "palette"] {
        assert!(Editor::try_from(editor).is_ok());
    }
    let mut missing = original.clone();
    missing.sections[0].items.pop();
    assert!(missing.validate().is_err());
    let mut duplicate = original.clone();
    duplicate.sections[0].items[0].id = SPACING.into();
    assert!(duplicate.validate().is_err());
    let mut bad = original.clone();
    bad.sections[1].items[0].editor = Editor::Palette;
    assert!(bad.validate().is_err());
    bad.sections[1].items[0].editor = Editor::Switch;
    assert!(bad.validate().is_err());
    let mut duplicate_section = original.clone();
    duplicate_section.sections[0].id = "sizing".into();
    assert!(duplicate_section.validate().is_err());
    let mut scope = original;
    scope.search = "missing".into();
    assert!(scope.validate().is_err());
}

#[test]
fn the_workspace_book_controls_scope_names_and_the_live_selection() {
    let test = "ui::preferences::panel::tests::the_workspace_book_controls_scope_names_and_the_live_selection";
    if !crate::ui::client_tests::isolated(test, false) {
        return;
    }
    let _lint = lint::Lint::new();
    let profile = crate::test_dir::new("rex-preferences-book-");
    let _app = crate::HostedRex::prepare(profile.path()).unwrap();
    assert!(open(None).is_err());
    let mut book = fixture();
    book.search = "sizing".into();
    book.sections[1].items[0].label = "Letter spacing".into();
    install(Ok(book.clone())).unwrap();
    open(None).unwrap();
    let window = PANEL.lock().unwrap().window.clone().unwrap();
    let nodes = || lint::drawn(&window, |cx| agent::tree(cx).nodes);
    let first = nodes();
    assert_eq!(first.iter().filter(|n| n.role == "Row").count(), 2);
    assert!(first.iter().any(|n| n.role == "TextInput" && n.name.as_deref() == Some("Letter spacing")));
    lint::drawn(&window, |cx| {
        cx.update_main_view(|v: &mut Panel, cx| {
            v.field.focus(cx);
            v.field.update(cx, |f, cx| f.replace_all("1.25", cx));
        })
        .unwrap();
    });
    book.sections[1].items[0].label = "Cell spacing".into();
    book.sections[1].items.reverse();
    book.sections.reverse();
    install(Ok(book.clone())).unwrap();
    let after = nodes();
    assert!(after.iter().any(|n| n.role == "TextInput" && n.name.as_deref() == Some("Cell spacing") && n.value.as_deref() == Some("1.25") && n.focused));
    assert_eq!(otalk::current().value(SPACING), "0");
    open(Some(FILL)).unwrap();
    assert!(nodes().iter().any(|n| n.role == "CheckBox" && n.name.as_deref() == Some(words::tr("Fill the tab strip"))));
    book.sections.clear();
    assert!(install(Ok(book)).is_err());
    assert!(open(None).is_err());
}
