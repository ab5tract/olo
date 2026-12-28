use super::*;
use crate::settings::Settings;

fn loaded(model: &mut SettingsModel, source: &str) -> Draft {
    let (effect, reply) = ThemeEdit::read("load", source).unwrap().apply(model).unwrap();
    assert_eq!(effect, Effect::None);
    serde_json::from_value(reply["draft"].clone()).unwrap()
}

fn request(operation: &str, draft: &Draft) -> Result<ThemeEdit, String> {
    ThemeEdit::read(operation, &serde_json::to_string(draft).unwrap())
}

#[test]
fn a_theme_survives_a_profile_upgrade_another_selection_and_a_rename() {
    let root = tempfile::tempdir().unwrap();
    let native = Settings::default();
    SettingsModel::from_native(&native).save(root.path()).unwrap();
    let old = std::fs::read_to_string(root.path().join("preferences.json")).unwrap();
    assert!(!old.contains("custom_themes"));
    let mut model = SettingsModel::load(root.path(), &native).unwrap();
    let mut draft = loaded(&mut model, "light");
    draft.name = "Sea glass".into();
    draft.colors[0] = "#fefefe".into();
    draft.colors[3] = "#122334".into();
    draft.colors[5] = "#423110".into();
    draft.colors[21] = "#223344".into();
    draft.colors[261] = "#fedcba".into();
    draft.extended = true;
    let save = request("save", &draft).unwrap();
    assert!(save.confirmation().unwrap().1.contains("Sea glass"));
    assert_eq!(save.apply(&mut model).unwrap().0, Effect::Palette);
    let mut copy = loaded(&mut model, "saved:Sea glass");
    copy.original.clear();
    copy.name = "China blue".into();
    request("save", &copy).unwrap().apply(&mut model).unwrap();
    model.save(root.path()).unwrap();
    let mut reopened = SettingsModel::load(root.path(), &native).unwrap();
    assert_eq!(reopened.custom_names(false).count(), 2);
    assert_eq!(reopened.text(LIGHT), "China blue");
    reopened.change_theme("sea GLASS", ThemeMode::Light).unwrap();
    assert_eq!(reopened.preview(&native, &olo_theme::Palette::light()), draft.theme().unwrap());
    let mut edit = loaded(&mut reopened, "light");
    edit.name = "Deep water".into();
    edit.colors[0] = "#060820".into();
    request("save", &edit).unwrap().apply(&mut reopened).unwrap();
    assert_eq!(reopened.text(DARK), "Deep water");
    assert_eq!(reopened.text(LIGHT), "");
    assert!(reopened.custom_by_name("Sea glass").is_none());
    assert!(reopened.custom_by_name("China blue").is_some());

    let current = loaded(&mut reopened, "dark");
    let remove = request("delete", &current).unwrap();
    assert!(remove.confirmation().unwrap().1.contains("Deep water"));
    remove.apply(&mut reopened).unwrap();
    assert!(reopened.custom_by_name("Deep water").is_none());
    assert_eq!(reopened.text(DARK), "");
    assert!(reopened.custom_by_name("China blue").is_some());
}

#[test]
fn an_invalid_or_outdated_editor_cannot_replace_either_palette() {
    let mut model = SettingsModel::from_native(&Settings::default());
    let mut draft = loaded(&mut model, "dark");
    assert!(request("save", &draft).is_err());
    draft.name = "Night ferry".into();
    let mut invalid = draft.clone();
    invalid.colors[3] = "ffaa".into();
    assert!(request("save", &invalid).is_err());
    invalid.colors.clear();
    assert!(request("save", &invalid).is_err());
    request("save", &draft).unwrap().apply(&mut model).unwrap();
    let mut duplicate = loaded(&mut model, "saved:Night ferry");
    let remove = request("delete", &duplicate).unwrap();
    duplicate.original.clear();
    duplicate.name = "night FERRY".into();
    let saved = model.choices.clone();
    assert!(request("save", &duplicate).unwrap().apply(&mut model).is_err());
    assert_eq!(model.choices, saved);
    model.apply(LIGHT, &json!({"value":"4=#0acc71"})).unwrap();
    let newer = model.choices.clone();
    assert!(remove.apply(&mut model).is_err());
    assert!(request("save", &draft).unwrap().apply(&mut model).is_err());
    assert_eq!(model.choices, newer);
}

#[test]
fn generating_and_resetting_extended_slots_never_changes_the_running_theme() {
    let mut model = SettingsModel::from_native(&Settings::default());
    let mut draft = loaded(&mut model, "light");
    let saved = model.choices.clone();
    draft.colors[22] = "#122334".into();
    draft.colors[261] = "#071523".into();
    draft.kept = vec![16, 255];
    let generate = request("generate", &draft).unwrap();
    assert!(generate.confirmation().is_none());
    let (effect, reply) = generate.apply(&mut model).unwrap();
    let changed: Draft = serde_json::from_value(reply["draft"].clone()).unwrap();
    assert_eq!(effect, Effect::None);
    assert!(changed.extended);
    assert_eq!(changed.colors[22], draft.colors[22]);
    assert_eq!(changed.colors[261], draft.colors[261]);
    assert_eq!(changed.colors[..22], draft.colors[..22]);
    let (_, reply) = request("standard", &changed).unwrap().apply(&mut model).unwrap();
    let reset: Draft = serde_json::from_value(reply["draft"].clone()).unwrap();
    assert!(reset.kept.is_empty());
    assert!(!reset.extended);
    assert_eq!(reset.theme().unwrap().palette[16..], default_palette()[16..]);
    assert_eq!(model.choices, saved);
}

#[test]
fn the_editor_loads_each_active_palette_even_when_appearance_is_forced() {
    let native = Settings::default();
    let mut model = SettingsModel::from_native(&native);
    let scheme = "client.setting.interface.appearance.scheme";
    let palette = "client.setting.terminal.colors.palette";
    model.apply(scheme, &json!({"value":"dark"})).unwrap();
    model.apply(EXT_LIGHT, &json!({"value":true})).unwrap();
    model.apply(DARK, &json!({"value":"27=#ff11cc"})).unwrap();
    let dark = loaded(&mut model, "dark");
    assert_eq!(dark.colors[ROLES + 27], "#ff11cc");
    model.apply(EXT_DARK, &json!({"value":false})).unwrap();
    let unchanged = model.choices.clone();
    let light = loaded(&mut model, "light");
    assert!(light.extended);
    let dark = loaded(&mut model, "dark");
    assert!(!dark.extended);
    assert_eq!(dark.theme().unwrap().palette[16..], default_palette()[16..]);
    assert_eq!(model.choices, unchanged);
    let look = olo_kit::theme::palette();
    assert_eq!(dark.theme().unwrap().palette, model.preview(&native, &look).palette);
    assert_eq!(loaded(&mut model, "current").colors, dark.colors);
    model.apply(scheme, &json!({"value":"light"})).unwrap();
    assert_eq!(light.theme().unwrap().palette, model.preview(&native, &look).palette);
    assert_eq!(loaded(&mut model, "current").colors, light.colors);
    let mut copy = light;
    copy.name = "May skies".into();
    model.apply(palette, &json!({"value":false})).unwrap();
    assert_eq!(loaded(&mut model, "light").theme().unwrap().palette, default_palette());
    assert!(request("save", &copy).unwrap().apply(&mut model).is_err());
}
