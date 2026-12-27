//! DeskCalc's two-line display and the raised keys beneath it.

use super::{Node, Props as _, Window, gestures};
use crate::inputs::Inputs;
use olo_kit::{
    ClickEvent, Cx, Element, FontWeight, InteractiveElement as _, KeyDownEvent, Menu, MouseButton, MouseDownEvent, ParentElement as _, Styled as _, ViewRef, WindowCx, agent, canvas, control_canvas,
    div, menu, px, style, theme, widgets::TextField,
};
use otalk_lang::library::{MAX_CONTEXT_ITEMS, valid_context_label};
use otalk_runtime::View;

const DISPLAY: f32 = 52.;
const INSET: f32 = 8.;
const PREVIOUS: f32 = 12.;
const ENTRY_TOP: f32 = 21.5;
const ENTRY_HEIGHT: f32 = 28.;

fn visible(n: &Node) -> bool {
    !n.flag("away") && !n.flag("hidden") && !n.flag("secret")
}

pub(crate) fn commands(view: &View) -> Option<&Node> {
    view.nodes.iter().find(|n| n.kind == "Commands" && visible(n) && !n.flag("disabled") && valid_context_label(gestures::caption(n)))
}

// Only a single readout with an optional keypad can size its window
// from the number of rows. A readout in another view is an ordinary field.
fn calculator(view: &View) -> Option<(&Node, Option<&Node>)> {
    let mut roots = view.nodes.iter().filter(|n| visible(n) && !matches!(n.kind.as_str(), "Title" | "Commands"));
    let panel = roots.next().filter(|n| n.kind == "Panel" && !n.flag("disabled"))?;
    if roots.next().is_some() {
        return None;
    }
    let mut children = panel.children.iter().filter(|n| visible(n));
    let display = children.next().filter(|n| n.kind == "Readout" && !n.flag("disabled"))?;
    let [field] = display.children.as_slice() else { return None };
    if !visible(field) || field.kind != "Field" || field.flag("many_lines") || field.flag("disabled") {
        return None;
    }
    let pad = children.next();
    if pad.is_some_and(|n| n.kind != "Keypad") || children.next().is_some() {
        return None;
    }
    Some((display, pad))
}

pub(crate) fn rows(view: &View) -> Option<usize> {
    let (_, pad) = calculator(view)?;
    let Some(pad) = pad else { return Some(0) };
    let columns = pad.usize("columns");
    if !(1..=12).contains(&columns) {
        return None;
    }
    let mut count = 0usize;
    for child in pad.children.iter().filter(|n| visible(n)) {
        if child.kind != "Button" {
            return None;
        }
        count += 1;
    }
    Some(count.div_ceil(columns))
}

fn focused(w: &Window, cx: &WindowCx) -> Option<ViewRef<TextField>> {
    let (display, _) = calculator(w.component_view()?)?;
    let field = w.controls.inputs.readout(display)?;
    (field.is_focused(cx) && field.read(cx).enabled() && !field.read(cx).is_composing()).then(|| field.downgrade())
}

fn edit(command: &str) -> bool {
    matches!(command, "undo" | "redo" | "copy" | "paste")
}

fn enabled_edit(menu: &Menu, command: &str) -> bool {
    edit(command) && menu.items.iter().any(|item| matches!(item, menu::MenuItem::Action(a) if a.enabled && a.command == command))
}

fn event(button: &Node) -> Option<&'static str> {
    ["press", "double_press"].into_iter().find(|action| !button.flag("disabled") && button.callbacks.contains_key(*action))
}

fn items(n: &Node) -> impl Iterator<Item = &Node> {
    n.children.iter().filter(|c| visible(c) && (c.kind == "Line" || c.kind == "Button" && valid_context_label(gestures::caption(c)))).take(MAX_CONTEXT_ITEMS)
}

pub(crate) fn menu(n: &Node, inputs: &Inputs, cx: &WindowCx) -> Menu {
    let mut menu = Menu::new(gestures::caption(n).to_owned());
    // The host supplies editing commands. App buttons always dispatch
    // through their own callback, even one with an ID such as "paste".
    for item in inputs.menu(cx).items {
        if let menu::MenuItem::Action(action) = item
            && edit(&action.command)
        {
            if action.command == "copy" {
                menu = menu.separator();
            }
            menu.items.push(menu::MenuItem::Action(action));
        }
    }
    let mut separate = true;
    for child in items(n) {
        if child.kind == "Line" {
            separate = true;
            continue;
        }
        if separate {
            menu = menu.separator();
            separate = false;
        }
        menu = menu.item(gestures::caption(child).to_owned(), format!("otalk:{}", child.key)).enabled(event(child).is_some()).checked(child.flag("selected"));
    }
    menu
}

pub(crate) fn shortcut(w: &mut Window, event: &KeyDownEvent, cx: &mut Cx<Window>) -> bool {
    let key = &event.keystroke;
    if key.composing || !key.modifiers.modified() || focused(w, cx).is_none() {
        return false;
    }
    let Some(command) = menu::shortcut_command(cx, key) else { return false };
    if !enabled_edit(&w.controls.inputs.menu(cx), &command) || !w.controls.inputs.command(&command, cx) {
        return false;
    }
    true
}

pub(crate) fn context(w: &mut Window, commands_key: &str, press: &MouseDownEvent, cx: &mut Cx<Window>) {
    if press.button != MouseButton::Right {
        return;
    }
    let Some(view) = w.component_view() else { return };
    let Some(node) = commands(view).filter(|n| n.key == commands_key) else { return };
    // Right-clicking the inset blurs the field before the menu opens.
    // Restore the calculator's entry before asking which edits are available.
    if let Some((display, _)) = calculator(view)
        && display.children[0].flag("focus")
        && let Some(entry) = w.controls.inputs.readout(display)
        && !entry.is_focused(cx)
        && entry.read(cx).enabled()
        && !entry.read(cx).is_composing()
    {
        entry.focus(cx);
    }
    let parent = node.key.clone();
    let caption = gestures::caption(node).to_owned();
    let popup = menu(node, &w.controls.inputs, cx);
    let field = focused(w, cx);
    let revision = w.revision_id();
    let original = popup.clone();
    let available = items(node).filter_map(|n| Some((n.key.clone(), gestures::caption(n).to_owned(), n.flag("selected"), event(n)?))).collect::<Vec<_>>();
    let choose = cx.listener(move |w: &mut Window, command: &str, cx| {
        let Some(current) = w.component_view().and_then(commands) else { return };
        if w.revision_id() != revision || current.key != parent || gestures::caption(current) != caption {
            return;
        }
        if let Some(key) = command.strip_prefix("otalk:") {
            let Some((_, label, selected, event)) = available.iter().find(|(id, ..)| id == key) else { return };
            if !items(current).any(|n| n.kind == "Button" && n.key == key) {
                return;
            }
            let item = gestures::PopupButton { parent: parent.clone(), kind: "Commands", caption: caption.clone(), tab: None, label: label.clone().into(), selected: *selected, event: *event };
            w.invoke_guarded(key, *event, vec![], gestures::Guard::Button(Box::new(item)), cx);
        } else if field.is_some() && focused(w, cx) == field && enabled_edit(&original, command) && enabled_edit(&w.controls.inputs.menu(cx), command) {
            w.controls.inputs.command(command, cx);
        }
    });
    cx.stop_propagation();
    menu::context_menu(cx, popup, press.position, choose);
}

// Keep the end of the expression in view, including its last operand.
fn end_fit(text: &str, font: &olo_kit::Font, room: f32) -> String {
    let fits = |s: &str| f32::from(style::text_width(s.to_owned(), PREVIOUS, font.clone())) <= room;
    if fits(text) {
        return text.to_owned();
    }
    if !fits("…") {
        return String::new();
    }
    let (mut left, mut right) = (0, text.len());
    while left < right {
        let mid = text.floor_char_boundary(left + (right - left) / 2);
        if fits(&format!("…{}", &text[mid..])) {
            right = mid;
        } else {
            left = text.ceil_char_boundary(mid + 1);
        }
    }
    format!("…{}", &text[left..])
}

fn dismiss(w: &mut Window, key: &str, cx: &mut Cx<Window>) {
    if w.component_node(key).is_some_and(|n| n.kind == "Readout" && !n.string("problem").is_empty()) {
        w.invoke(key, "press", vec![], cx);
    }
}

pub(super) fn readout(n: &Node, inputs: &Inputs, cx: &mut Cx<Window>) -> Element {
    let Some(field) = inputs.readout(n) else { return div().hidden() };
    let previous = style::one_line(n.string("previous")).into_owned();
    let problem = style::one_line(n.string("problem")).into_owned();
    let failed = !problem.is_empty();
    let paint = style::key((&previous, &problem));
    let well = canvas(move |g, b| {
        let p = theme::palette();
        style::fill_rect(g, b, style::c(p.document_background));
        style::sunken(g, b, &p, false);
        let font = style::ui_font(FontWeight::NORMAL);
        let right = b.right() - px(INSET);
        let room = b.size.width - px(2. * INSET);
        if !previous.is_empty() {
            let shown = end_fit(&previous, &font, f32::from(room));
            let mid = style::snap_coord(g, b.top() + px(12.5));
            let bounds = style::label(g, right, mid, style::Align::Right, shown, PREVIOUS, font.clone(), style::secondary_text(&p));
            g.agent(agent::Node::label(previous.clone(), bounds));
        }
        if failed {
            let mid = style::snap_coord(g, b.top() + px(ENTRY_TOP + ENTRY_HEIGHT / 2.));
            let bounds = style::label_fit(g, right, mid, style::Align::Right, problem.clone(), 15., font, style::c(p.failure), room);
            g.agent(agent::Node::label(problem.clone(), bounds));
        }
    })
    .paint_key(paint)
    .absolute()
    .inset_0();
    let line = div().absolute().left(px(INSET)).right(px(INSET)).top(px(ENTRY_TOP)).h(px(ENTRY_HEIGHT)).child(field);
    let display = div().relative().min_w_0().h(px(DISPLAY)).flex_shrink_0().child(well);
    if !failed {
        return display.child(line);
    }
    // The field keeps the keyboard and its undo history under the error.
    // An arrow can still move the caret as the message goes away.
    let key = n.key.clone();
    let click = key.clone();
    let cover = div().absolute().inset_0().on_mouse_down(
        MouseButton::Left,
        cx.listener(move |w: &mut Window, _: &MouseDownEvent, cx| {
            cx.stop_propagation();
            w.controls.inputs.focus_entry(cx);
            dismiss(w, &click, cx);
        }),
    );
    display.child(line.opacity(0.)).child(cover).capture_key_down(cx.listener(move |w: &mut Window, e: &KeyDownEvent, cx| {
        if !e.keystroke.composing && matches!(e.keystroke.key.as_str(), "left" | "right" | "home" | "end") {
            dismiss(w, &key, cx);
        }
    }))
}

pub(super) fn key(n: &Node, cx: &mut Cx<Window>, inputs: &Inputs) -> Element {
    let full = if n.string("label").is_empty() { n.label() } else { n.string("label") };
    let label = style::one_line(full).into_owned();
    let pressed = n.flag("selected") || inputs.flashed(&label);
    let paint = style::key((&label, pressed));
    let single = n.callbacks.contains_key("press");
    let double = n.callbacks.contains_key("double_press");
    let enabled = !n.flag("disabled") && (single || double || gestures::enabled(n));
    let target = n.key.clone();
    let button = control_canvas(move |g, b, state| {
        let p = theme::palette();
        let base = p.control_background;
        let down = state.pressed || pressed;
        let (top, bottom) = if down {
            (style::shade(&p, base, 1.2), style::shade(&p, base, 1.12))
        } else if state.hovered {
            (style::tint(base, 0.7), style::shade(&p, base, 1.02))
        } else {
            (style::tint(base, 0.85), style::shade(&p, base, 1.06))
        };
        let inner = style::inset(g, b, 1.);
        style::vgradient(g, inner, top, bottom);
        style::frame_rect(g, b, style::shade(&p, p.panel_background, 1.6));
        if down {
            style::bevel(g, inner, style::shade(&p, base, 1.35), style::shade(&p, base, 1.1));
        } else {
            style::bevel(g, inner, style::c(p.shine), style::shade(&p, base, 1.2));
        }
        let offset = if down { px(1.) } else { px(0.) };
        let size = (f32::from(b.size.height) * 0.42).clamp(10., 28.).round();
        let c = b.center();
        let room = (b.size.width - px(4.)).max(px(0.));
        style::label_fit(g, c.x + offset, c.y + offset, style::Align::Center, label.clone(), size, style::ui_font(FontWeight::NORMAL), style::c(p.control_text), room);
    })
    .paint_key(paint)
    .h_full()
    .min_w_0()
    .disabled(!enabled);
    // Controls::describe gives the key its full accessible name even
    // when its face shows a symbol or a shorter caption.
    if !single && !double {
        return button;
    }
    button.on_click(cx.listener(move |w: &mut Window, e: &ClickEvent, cx| {
        if !e.standard_click() {
            return;
        }
        cx.stop_propagation();
        if !e.is_keyboard() {
            w.controls.inputs.focus_entry(cx);
        }
        if double && (e.click_count() == 2 || !single && e.is_keyboard()) {
            w.invoke(&target, "double_press", vec![], cx);
        } else if single {
            w.invoke(&target, "press", vec![], cx);
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Desktop, Hub};
    use olo_kit::{Proxy, TextInputEvent, WindowHandle, lint, point, review};
    use std::{sync::Arc, time::Duration};

    const DISPLAY_APP: &str = r#"app Numbers {
        state line = "2+3"
        state result = false
        state trouble = ""
        state changes = 0
        action show() { line = "5"; result = true; trouble = "" }
        action edit(t: Text) { changes += 1; line = t; result = false; trouble = "" }
        view {
            Panel {
                Readout(previous: if result { "2+3 =" } else { "" }, problem: trouble, selected: result,
                        id: "display", name: "Display", press: () => trouble = "") {
                    Field(line, name: "Expression", id: "entry", change: t => edit(t), focus: true, at_end: true)
                }
                Keypad(columns: 3, name: "Keys") {
                    Button("=", name: "Equals", press: () => show())
                    Button("C", name: "Clear", press: () => { line = ""; result = false })
                    Button("!", name: "Report error", press: () => trouble = "Check the expression")
                }
                Text("{changes}", name: "Changes", id: "changes")
            }
        }
    }"#;

    fn open_source(app: &str) -> Hub {
        let program = Arc::new(otalk_lang::compile(otalk_lang::Inputs { app, ..Default::default() }).unwrap_or_else(|e| panic!("{}", e.show())));
        let mut desktop = Desktop::new("olo.otalk-readout", "Numbers", move || Ok(otalk_runtime::Runtime::new(program.clone())?)).size(360., 300.);
        desktop.options.foundation = crate::Foundation::Calculator;
        let mut hub = Hub::new(Arc::new(desktop.options), Proxy::new(|_| {}));
        hub.open(None);
        lint::until_drawn(&hub.windows[&1], "the calculator", |w, _| w.component_node("entry").is_some());
        hub
    }

    fn open() -> Hub {
        let hub = open_source(DISPLAY_APP);
        expect(&hub.windows[&1], "2+3", "0");
        hub
    }

    fn expect(window: &WindowHandle<Window>, text: &'static str, changes: &'static str) {
        lint::until_drawn(window, "the expression and its edit count", move |w, _| {
            w.component_node("entry").is_some_and(|n| n.string("text") == text) && w.component_node("changes").is_some_and(|n| n.string("content") == changes)
        });
        let nodes = lint::nodes(window);
        let field = nodes.iter().find(|n| n.role == "TextInput" && n.name.as_deref() == Some("Expression")).unwrap();
        assert!(field.focused, "{field:?}");
        assert_eq!(field.value.as_deref().unwrap_or(""), text);
    }

    fn click(window: &WindowHandle<Window>, name: &str) {
        let nodes = lint::nodes(window);
        let button = nodes.iter().find(|n| !n.offscreen && n.name.as_deref() == Some(name)).unwrap_or_else(|| panic!("Missing {name} in {nodes:?}"));
        let at = point(px(button.x + button.width / 2.), px(button.y + button.height / 2.));
        lint::drawn(window, move |cx| cx.headless_click(at));
    }

    fn command(window: &WindowHandle<Window>, command: &'static str) {
        assert!(lint::drawn(window, move |cx| cx.update_main_view(|w: &mut Window, cx| w.controls.inputs.command(command, cx)).unwrap()));
    }

    #[test]
    fn keypad_changes_and_typing_share_undo_without_echoing_into_the_app() {
        let _lint = lint::Lint::new();
        let hub = open();
        let window = &hub.windows[&1];
        click(window, "Equals");
        expect(window, "5", "0");
        let ink = lint::drawn(window, review::drawn_text);
        assert!(ink.iter().any(|t| t.label == "="), "{ink:?}");
        assert!(ink.iter().any(|t| t.label == "2+3 ="), "{ink:?}");
        lint::drawn(window, |cx| cx.headless_text_input(TextInputEvent::Insert("9".into())));
        expect(window, "9", "1");
        command(window, "undo");
        expect(window, "5", "2");
        command(window, "undo");
        expect(window, "2+3", "3");
        command(window, "redo");
        expect(window, "5", "4");
        click(window, "Clear");
        expect(window, "", "4");
        command(window, "undo");
        expect(window, "5", "5");
        window.close();
    }

    #[test]
    fn undo_after_a_typed_equals_does_not_evaluate_again() {
        let _lint = lint::Lint::new();
        let source = DISPLAY_APP.replace("line = t; result = false", "if t.ends_with(\"=\") { show() } else { line = t; result = false }");
        let hub = open_source(&source);
        let window = &hub.windows[&1];
        lint::drawn(window, |cx| cx.headless_text_input(TextInputEvent::Insert("=".into())));
        expect(window, "5", "1");
        command(window, "undo");
        expect(window, "2+3", "2");
        command(window, "redo");
        expect(window, "5", "3");
        window.close();
    }

    #[test]
    fn a_caret_key_or_a_click_dismisses_an_error_and_operators_extend_a_result() {
        let _lint = lint::Lint::new();
        let hub = open();
        let window = &hub.windows[&1];
        for keyboard in [true, false] {
            click(window, "Report error");
            lint::until_drawn(window, "a visible error", |w, _| w.component_node("display").is_some_and(|n| !n.string("problem").is_empty()));
            if keyboard {
                lint::drawn(window, |cx| cx.headless_key("left")).recv_timeout(Duration::from_secs(5)).unwrap();
            } else {
                click(window, "Check the expression");
            }
            lint::until_drawn(window, "the editable expression", |w, _| w.component_node("display").is_some_and(|n| n.string("problem").is_empty()));
            expect(window, "2+3", "0");
        }
        click(window, "Equals");
        expect(window, "5", "0");
        lint::drawn(window, |cx| cx.headless_text_input(TextInputEvent::Insert("+".into())));
        expect(window, "5+", "1");
        window.close();
    }

    const OPTIONS: &str = r#"app Numbers {
        state line = "12"
        state compact = false
        state version = 1
        view {
            Commands("DeskCalc", id: "options") {
                Button("No Keypad", id: "compact", selected: compact, press: () => compact = !compact)
                Line()
                Button("Use {version}", id: "paste", press: () => line = "{version}")
                Button("Unavailable", id: "disabled", disabled: true, press: () => line = "Disabled")
            }
            Panel {
                Readout(id: "display") {
                    Field(line, name: "Expression", id: "entry", focus: true, at_end: true, change: t => line = t)
                }
                if !compact {
                    Keypad(columns: 2) {
                        Button("Next", id: "next", press: () => version += 1)
                        Button("C", press: () => line = "")
                    }
                }
            }
        }
    }"#;

    fn popup(window: &WindowHandle<Window>) {
        for down in [true, false] {
            lint::drawn(window, move |cx| cx.headless_button(point(px(6.), px(6.)), MouseButton::Right, down)).recv_timeout(Duration::from_secs(5)).unwrap();
        }
    }

    #[test]
    fn context_actions_cannot_replace_edit_commands_or_use_a_stale_caption() {
        let _lint = lint::Lint::new();
        let hub = open_source(OPTIONS);
        let window = &hub.windows[&1];
        lint::until_drawn(window, "one keypad row", |w, cx| !cx.resize_pending() && w.component_view().and_then(rows) == Some(1));
        popup(window);
        let entries = lint::drawn(window, |cx| menu::shown(cx).unwrap().entries("").entries);
        let ids = entries.iter().map(|e| e.command.as_str()).collect::<Vec<_>>();
        assert_eq!(ids, ["undo", "redo", "copy", "paste", "otalk:compact", "otalk:paste", "otalk:disabled"]);
        assert!(!entries[0].enabled && !entries[1].enabled && entries[2].enabled && !entries[6].enabled);
        lint::drawn(window, |cx| cx.update_main_view(|w: &mut Window, cx| w.invoke("next", "press", vec![], cx)).unwrap());
        lint::until_drawn(window, "the changed caption", |w, _| w.component_node("paste").is_some_and(|n| n.label() == "Use 2"));
        assert!(lint::drawn(window, |cx| menu::choose_shown(cx, "otalk:paste")));
        popup(window);
        assert!(lint::drawn(window, |cx| menu::choose_shown(cx, "otalk:compact")));
        lint::until_drawn(window, "the display alone", |w, cx| !cx.resize_pending() && w.component_view().and_then(rows) == Some(0));
        assert!(lint::nodes(window).iter().any(|n| n.role == "TextInput" && n.focused && n.name.as_deref() == Some("Expression")));
        assert!(lint::drawn(window, |cx| cx.update_main_view(|w: &mut Window, _| w.component_node("entry").unwrap().string("text") == "12").unwrap()));
        popup(window);
        assert!(lint::drawn(window, |cx| menu::choose_shown(cx, "otalk:paste")));
        lint::until_drawn(window, "the current menu action", |w, _| w.component_node("entry").is_some_and(|n| n.string("text") == "2"));
        lint::drawn(window, |cx| cx.headless_key("ctrl-z")).recv_timeout(Duration::from_secs(5)).unwrap();
        lint::until_drawn(window, "the previous expression", |w, _| w.component_node("entry").is_some_and(|n| n.string("text") == "12"));
        window.close();
    }
}
