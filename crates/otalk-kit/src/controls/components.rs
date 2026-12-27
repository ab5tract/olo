//! Keep the same otalk control and callback when a row of choices folds.

use super::{Node, Props, Window, art};
use crate::bridge::gestures::{Guard, Picker, PopupButton, buttons, caption as label, current_tab};
use olo_kit::{
    ClickEvent, Corner, Cx, Element, IntoElement as _, Menu, SharedString, menu, metrics as m,
    widgets::{Button, MenuField, Segment, SegmentedControl, button_width_of, segmented_width},
};
use serde_json::Value;
use std::sync::Arc;

fn available(n: &Node, room: f32) -> f32 {
    room.min(n.number("max_width").unwrap_or(room)).min(n.number("width").unwrap_or(room)).max(1.)
}

fn options(n: &Node) -> impl Iterator<Item = &str> {
    n.props.get("options").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
}

fn field_name(n: &Node, fallback: &'static str) -> SharedString {
    if n.label().is_empty() { fallback.into() } else { n.label().to_owned().into() }
}

pub(super) fn choices(n: &Node, flow: super::layout::Flow<'_>, cx: &mut Cx<Window>) -> Element {
    let room = available(n, flow.width);
    let labels: Vec<SharedString> = options(n).map(|s| s.to_owned().into()).collect();
    let chosen = n.usize("chosen");
    let enabled = !labels.is_empty() && n.callbacks.contains_key("change");
    let segments = match n.string("presentation") {
        "menu" => false,
        "segments" => true,
        _ => labels.len() <= 4,
    };
    let key = n.key.clone();
    let selection = Arc::new(Picker { caption: n.label().to_owned(), chosen, options: labels.clone() });
    let change = cx.listener(move |w: &mut Window, i: &usize, cx| {
        cx.stop_propagation();
        if w.component_node(&key).is_some() {
            w.invoke_guarded(&key, "change", vec![(*i).into()], Guard::Picker(selection.clone()), cx);
        }
    });
    if segments && !labels.is_empty() {
        let items: Vec<_> = labels.iter().cloned().map(Segment::new).collect();
        let width = segmented_width(&items);
        if width <= room {
            let control = SegmentedControl::new(n.key.clone(), items, chosen).width(width).enabled(enabled).on_choose(change).into_element();
            let icon = n.props.get("subjects").and_then(|list| list.get(chosen)).and_then(Value::as_str).and_then(art::subject);
            if let Some(icon) = icon.filter(|_| width + m::SPACING + 28. <= room) {
                return art::alongside(control, icon, 28.);
            }
            return control;
        }
    }
    let field = MenuField::new(n.key.clone(), labels, chosen).name(field_name(n, "Choices")).enabled(enabled).on_change(change);
    // A wrapping toolbar reserves room for segments on the current line.
    // Its menu can move to the next line with the longest option intact.
    let width = field.natural_width().min(available(n, flow.limit.unwrap_or(flow.width)));
    field.width(width).into_element()
}

fn action(button: &Node) -> Option<&'static str> {
    ["press", "double_press"].into_iter().find(|event| button.callbacks.contains_key(*event))
}

// Only direct buttons belong to the popup. Keep their public identities,
// since a fresh render assigns fresh callback IDs even for the same action.
struct Command {
    key: String,
    label: SharedString,
    event: Option<&'static str>,
    selected: bool,
}

impl Command {
    fn new(button: &Node) -> Self {
        Self { key: button.key.clone(), label: label(button).to_owned().into(), event: action(button), selected: button.flag("selected") }
    }

    fn invoke(&self, w: &mut Window, parent: &str, kind: &'static str, caption: &str, tab: Option<&str>, cx: &mut Cx<Window>) {
        let Some(event) = self.event else { return };
        let item = PopupButton { parent: parent.into(), kind, caption: caption.into(), tab: tab.map(str::to_owned), label: self.label.clone(), selected: self.selected, event };
        if w.component_node(parent).is_some() {
            w.invoke_guarded(&self.key, event, Vec::new(), Guard::Button(Box::new(item)), cx);
        }
    }
}

pub(super) fn menu(n: &Node, room: f32, cx: &mut Cx<Window>) -> Element {
    let key = n.key.clone();
    let title = label(n).to_owned();
    let room = available(n, room);
    // The kit fits a plain button's caption. A disclosure button needs
    // room for the entire caption and its triangle.
    let mut button = Button::new(title.clone()).menu();
    if button.natural_width() > room {
        button = Button::new(title.clone()).max_width(room);
    }
    button
        .id(n.key.clone())
        .enabled(buttons(n).any(|item| action(item).is_some()))
        .on_click(cx.listener(move |w: &mut Window, e: &ClickEvent, cx| {
            if !e.standard_click() {
                return;
            }
            cx.stop_propagation();
            let Some(node) = w.component_node(&key).filter(|node| node.kind == "CommandMenu" && label(node) == title) else { return };
            let entries: Vec<_> = buttons(node).map(Command::new).collect();
            let mut popup = Menu::new(title.clone());
            for item in &entries {
                popup = popup.item(item.label.clone(), format!("otalk:{}", item.key)).checked(item.selected).enabled(item.event.is_some());
            }
            let parent = key.clone();
            let caption = title.clone();
            let revision = w.revision_id();
            let choose = cx.listener(move |w: &mut Window, command: &str, cx| {
                if w.revision_id() == revision
                    && let Some(key) = command.strip_prefix("otalk:")
                    && let Some(item) = entries.iter().find(|item| item.key == key)
                {
                    item.invoke(w, &parent, "CommandMenu", &caption, None, cx);
                }
            });
            let bounds = cx.listener_bounds();
            menu::popup(cx, popup, bounds, Corner::BottomLeft, choose);
        }))
        .into_element()
}

pub(super) fn tabs(n: &Node, room: f32, cx: &mut Cx<Window>) -> Option<Element> {
    let count = buttons(n).count();
    if count == 0 {
        return None;
    }
    // The bar gives each tab the same cap. A short title cannot lend
    // its spare space to the longest one.
    if count <= 5 {
        let cap = (room - m::SPACING * (count - 1) as f32) / count as f32;
        if buttons(n).all(|tab| button_width_of(label(tab).to_owned(), false) <= cap) {
            return None;
        }
    }
    let mut tabs = Vec::new();
    let mut selected = usize::MAX;
    let mut current = String::new();
    for button in buttons(n) {
        let item = Command::new(button);
        if item.selected {
            current = item.label.to_string();
            if item.event.is_some() {
                selected = tabs.len();
            }
        }
        if item.event.is_some() {
            tabs.push(item);
        }
    }
    let parent = n.key.clone();
    let caption = n.label().to_owned();
    let active = current_tab(n).map(str::to_owned);
    let field = MenuField::new(parent.clone(), tabs.iter().map(|item| item.label.clone()).collect(), selected)
        .name(field_name(n, "Tabs"))
        .empty(current)
        .enabled(!tabs.is_empty())
        .opens_below()
        .notify_reselect(true)
        .on_change(cx.listener(move |w: &mut Window, index: &usize, cx| {
            cx.stop_propagation();
            if let Some(tab) = tabs.get(*index) {
                tab.invoke(w, &parent, "TabBar", &caption, active.as_deref(), cx);
            }
        }));
    Some(field.width(room).into_element())
}
