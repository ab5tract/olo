//! The kit falls back to these drawings when Olo has no installed copy.

macro_rules! icons {
    ($($name:literal),+ $(,)?) => {
        pub(crate) static ICONS: &[(&str, &[u8])] = &[
            $(($name, include_bytes!(concat!("../../../data/icons/svg/", $name, ".svg")))),+
        ];
    };
}

// otalk-pilot reads this list too. Include icons used only inside a view.
icons!(
    "activity",
    "ai",
    "application",
    "calculator",
    "calendar",
    "cpu",
    "datetime",
    "disk",
    "disk-usage",
    "display",
    "document",
    "folder",
    "games",
    "gpu",
    "home",
    "idea",
    "image",
    "language",
    "mail",
    "memory",
    "microphone",
    "music",
    "network",
    "new-document",
    "otalk-available",
    "otalk-cards",
    "otalk-counter",
    "otalk-effects",
    "otalk-fieldbook",
    "otalk-hours",
    "otalk-invoice",
    "otalk-note",
    "otalk-pantry",
    "otalk-thermometer",
    "otalk-train",
    "otalk-weight",
    "performance",
    "power",
    "process",
    "query",
    "ruler",
    "save-document",
    "screenshot",
    "sensors",
    "sound",
    "styled-edit",
    "system",
    "todo",
    "todo-done",
    "touchpad",
    "tracker",
    "video",
);

pub(super) fn register() {
    olo_xdg::register_embedded_icons(ICONS);
}

#[test]
fn standalone_icons_draw_without_installed_data() {
    assert!(ICONS.windows(2).all(|pair| pair[0].0 < pair[1].0));
    for &(name, bytes) in ICONS {
        assert!(olo_xdg::svg::render(bytes, 16, true).is_some(), "Cannot draw {name} at 16 px.");
    }
}
