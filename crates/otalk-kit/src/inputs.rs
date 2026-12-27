//! Native input identity outlasts a VM render. The revision of the latest
//! local edit protects text typed while a worker was answering.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    time::Duration,
};

use olo_kit::{
    Child, ClipboardItem, Cx, Element, IntoElement as _, Menu, ParentElement as _, Styled as _, TextInput as _, View as _, WindowCx,
    app_kit::TimerId,
    clipboard, div, style, undo,
    widgets::{TextControl, TextField, TextFieldEvent, text_field},
};
use otalk_runtime::{Node, View};
use serde::{Deserialize, Serialize};

use crate::{
    bridge::{Snapshot, Window},
    controls::Props as _,
    editor::{Edited, Page},
};

#[derive(Serialize, Deserialize)]
pub(crate) struct SavedInput {
    draft: Option<String>,
    selection: Range<usize>,
    offset: Option<(usize, f32)>,
    focused: bool,
}

#[derive(Default)]
pub(crate) struct Inputs {
    fields: HashMap<String, Input>,
    flash: Option<(char, TimerId)>,
}

pub(crate) enum ChildInput {
    Line(Child<TextField>),
    Document(Child<Page>),
}

struct Input {
    child: ChildInput,
    secret: bool,
    readout: bool,
    focus: bool,
    reveal: Option<u64>,
    pending: Option<u64>,
}

fn entry(owner: &Node) -> Option<&Node> {
    let [field] = owner.children.as_slice() else { return None };
    (owner.kind == "Readout" && field.kind == "Field" && !field.flag("many_lines") && !field.flag("secret")).then_some(field)
}

fn starts_number(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '.' | '(')
}

impl Inputs {
    pub(crate) fn update(&mut self, view: &View, saved: Option<&Snapshot>, serial: u64, cx: &mut Cx<Window>) {
        let mut present = HashSet::new();
        let mut displays = HashMap::new();
        for node in view.walk() {
            if is_input(node) {
                present.insert(node.key.as_str());
            } else if let Some(field) = entry(node) {
                displays.insert(field.key.as_str(), node.flag("selected"));
            }
        }
        self.fields.retain(|key, input| {
            // A successful change can remove the field that sent it.
            if input.pending.is_some_and(|n| n <= serial) {
                input.pending = None;
            }
            input.pending.is_some() || present.contains(key.as_str())
        });
        for node in view.walk().filter(|n| is_input(n)) {
            let secret = node.flag("secret");
            let field = single_line(node);
            let result = displays.get(node.key.as_str()).copied();
            let readout = result.is_some();
            let saved = saved.and_then(|s| s.inputs.get(&node.key)).filter(|_| !secret);
            let text = saved.and_then(|s| s.draft.as_deref()).unwrap_or_else(|| node.string("text"));
            let cleaned = readout.then(|| style::one_line(text));
            let text = cleaned.as_deref().unwrap_or(text);
            let input = self.fields.entry(node.key.clone()).or_insert_with(|| Input::new(node, text, readout, cx));
            if input.secret != secret || input.readout != readout || matches!(input.child, ChildInput::Line(_)) != field {
                *input = Input::new(node, text, readout, cx);
            }
            let editable = node.callbacks.contains_key("change");
            let focus = node.flag("focus");
            let ask = !node.flag("away") && ((focus && !input.focus) || saved.is_some_and(|s| s.focused));
            input.focus = focus;
            if saved.is_some_and(|s| s.draft.is_some()) {
                // Keep a recovered edit local until the next user edit.
                // Replaying its callback could repeat a committed action.
                input.pending = Some(u64::MAX);
            }
            match &input.child {
                ChildInput::Line(child) => {
                    child.update(cx, |f, cx| {
                        if !editable && f.is_composing() {
                            f.delete_marked_text(cx);
                        }
                        f.set_enabled(editable, cx);
                        if input.pending.is_none() && !f.is_composing() {
                            if f.text() != text {
                                if readout && editable && saved.is_none() {
                                    // A calculator can submit a typed expression
                                    // with “=”. Undo restores the expression alone
                                    // so the edit callback won't submit it again.
                                    if f.text().ends_with('=') && (result == Some(true) || f.text().strip_suffix('=') == Some(text)) {
                                        f.set_text(f.text().trim_end_matches('=').to_owned(), cx);
                                    }
                                    f.set_text_undoable(text, cx);
                                } else {
                                    f.set_text(text, cx);
                                }
                            }
                            if readout {
                                f.replace_next_typed(if result == Some(true) { Some(starts_number) } else { None });
                            }
                        }
                        f.set_name(node.string("name").to_owned(), cx);
                        if !readout {
                            f.set_font(node.flag("mono").then(|| style::mono_font(olo_kit::FontWeight::NORMAL)), node.font_size(), cx);
                        }
                        f.set_keeps_enter(node.callbacks.contains_key("enter"));
                        f.set_hint(node.string("hint").to_owned(), cx);
                        if let Some(s) = saved {
                            let from = f.text().floor_char_boundary(s.selection.start);
                            let to = f.text().floor_char_boundary(s.selection.end.max(from));
                            f.set_selection(from..to, cx);
                        } else if ask && !node.flag("at_end") {
                            f.select_all_text(cx);
                        }
                    });
                    if ask && editable {
                        child.focus(cx);
                    }
                }
                ChildInput::Document(child) => {
                    child.update(cx, |p, cx| {
                        if !editable {
                            p.cancel_composition(cx);
                        }
                        p.labels(node.string("name"), node.string("hint"), cx);
                        if input.pending.is_none() && !p.composing() {
                            p.set(text, node.font_size(), editable, cx);
                        } else {
                            p.configure(node.font_size(), editable, cx);
                        }
                        if let Some(s) = saved {
                            p.select(s.selection.clone(), s.offset, cx);
                        } else if let Some(reveal) = node.props.get("reveal_id").and_then(|v| v.as_u64())
                            && input.reveal != Some(reveal)
                            && let Some(number) = node.usize("reveal").checked_sub(1)
                        {
                            let at = if number == 0 { 0 } else { p.text().match_indices('\n').nth(number - 1).map_or(p.text().len(), |(i, _)| i + 1) };
                            p.select(at..at, None, cx);
                        }
                    });
                    input.reveal = node.props.get("reveal_id").and_then(|v| v.as_u64());
                    if ask && editable && !node.flag("away") {
                        child.focus(cx);
                    }
                }
            }
        }
    }

    pub(crate) fn has_pending_edit(&self) -> bool {
        self.fields.values().any(|input| input.pending.is_some())
    }

    pub(crate) fn failed(&mut self, serial: u64) {
        for input in self.fields.values_mut() {
            if input.pending == Some(serial) {
                input.pending = Some(u64::MAX);
            }
        }
    }

    pub(crate) fn changed(&mut self, key: &str, serial: u64, cx: &WindowCx) -> Option<usize> {
        let input = self.fields.get_mut(key)?;
        input.pending = Some(serial);
        Some(input.child.text(cx).len())
    }

    pub(crate) fn pending(&self, key: &str, serial: u64, secret: bool, cx: &WindowCx) -> Option<String> {
        let input = self.fields.get(key)?;
        (input.secret == secret && input.pending == Some(serial) && !input.child.composing(cx)).then(|| input.child.text(cx).to_owned())
    }

    pub(crate) fn composing(&self, cx: &WindowCx) -> bool {
        self.fields.values().any(|i| i.child.composing(cx))
    }

    pub(crate) fn dragging(&self, cx: &WindowCx) -> bool {
        self.fields.values().any(|i| i.child.dragging(cx))
    }

    pub(crate) fn cancel_drags(&self, cx: &mut WindowCx) {
        for input in self.fields.values() {
            if !input.child.dragging(cx) {
                continue;
            }
            match &input.child {
                ChildInput::Line(line) => line.update(cx, |field, _| field.cancel_drag()),
                ChildInput::Document(doc) => doc.update(cx, Page::cancel_drag),
            }
        }
    }

    pub(crate) fn save(&self, cx: &WindowCx) -> HashMap<String, SavedInput> {
        self.fields
            .iter()
            .filter(|(_, input)| !input.secret)
            .map(|(key, input)| {
                let child = &input.child;
                let draft = (input.pending.is_some() || child.composing(cx)).then(|| child.text(cx).to_owned());
                let (selection, offset) = match child {
                    ChildInput::Line(line) => (line.read(cx).selection(), None),
                    ChildInput::Document(doc) => (doc.read(cx).selection(), Some(doc.read(cx).position())),
                };
                (key.clone(), SavedInput { draft, selection, offset, focused: child.focused(cx) })
            })
            .collect()
    }

    // A keypad edits the one designated entry. Leave the focus
    // alone if the app has no such field or has more than one.
    pub(crate) fn focus_entry(&self, cx: &mut Cx<Window>) {
        let mut fields = self.fields.values().filter_map(|input| match &input.child {
            ChildInput::Line(field) if input.focus && !input.secret && field.read(cx).enabled() => Some(field),
            _ => None,
        });
        if let Some(field) = fields.next()
            && fields.next().is_none()
        {
            field.focus(cx);
        }
    }

    pub(crate) fn readout(&self, owner: &Node) -> Option<&Child<TextField>> {
        let node = entry(owner)?;
        let input = self.fields.get(&node.key)?;
        match &input.child {
            ChildInput::Line(field) if input.readout && !input.secret && !node.flag("away") => Some(field),
            _ => None,
        }
    }

    fn flash(&mut self, c: char, cx: &mut Cx<Window>) {
        let key = match c {
            '*' => '×',
            '/' => '÷',
            '-' => '−',
            _ if "0123456789.()=÷×+−^!EπC".contains(c) => c,
            _ => return,
        };
        if let Some((_, timer)) = self.flash.take() {
            cx.cancel(timer);
        }
        let timer = cx.after_do(Duration::from_millis(120), |window, cx| {
            window.controls.inputs.flash = None;
            cx.invalidate();
        });
        self.flash = Some((key, timer));
        cx.invalidate();
    }

    pub(crate) fn flashed(&self, label: &str) -> bool {
        self.flash.is_some_and(|(key, _)| label.len() == key.len_utf8() && label.starts_with(key))
    }

    pub(crate) fn clear_search(&self, key: &str, cx: &mut Cx<Window>) {
        if let Some(Input { child: ChildInput::Line(field), secret: false, .. }) = self.fields.get(key) {
            field.update(cx, |f, cx| {
                if f.enabled() && !f.is_composing() {
                    f.replace_all("", cx);
                }
            });
            field.focus(cx);
        }
    }

    pub(crate) fn draw(&self, node: &Node, problem: bool, cx: &WindowCx) -> Element {
        match &self.fields[&node.key].child {
            ChildInput::Line(line) if node.flag("bare") => div().min_w_0().h(olo_kit::px(olo_kit::metrics::CONTROL_HEIGHT.max(node.font_size()))).child(line),
            ChildInput::Line(line) => TextControl::new(cx, line).error(problem).into_element(),
            ChildInput::Document(doc) => div().min_h_0().min_w_0().child(doc),
        }
    }

    pub(crate) fn editing(&self, cx: &WindowCx) -> bool {
        self.focused(cx).is_some()
    }

    fn focused(&self, cx: &WindowCx) -> Option<&Input> {
        self.fields.values().find(|i| i.child.focused(cx))
    }

    pub(crate) fn menu(&self, cx: &WindowCx) -> Menu {
        let (undo, redo, cut, copy, paste, all) = self.focused(cx).map_or((false, false, false, false, false, false), |input| input.enabled(cx));
        undo::edit_items_named(Menu::new("Edit"), undo.then_some(""), redo.then_some(""))
            .separator()
            .item("Cut", "cut")
            .key("x")
            .enabled(cut)
            .item("Copy", "copy")
            .key("c")
            .enabled(copy)
            .item("Paste", "paste")
            .key("v")
            .enabled(paste)
            .separator()
            .item("Select All", "select-all")
            .key("a")
            .enabled(all)
    }

    pub(crate) fn command(&self, command: &str, cx: &mut WindowCx) -> bool {
        let Some(input) = self.focused(cx) else { return false };
        if input.child.composing(cx) {
            return false;
        }
        match &input.child {
            ChildInput::Document(page) => page.update(cx, |p, cx| p.command(command, cx)),
            ChildInput::Line(line) => line.update(cx, |field, cx| {
                match command {
                    "undo" => field.undo_step(cx),
                    "redo" => field.redo_step(cx),
                    "cut" if !input.secret && !field.selection().is_empty() => {
                        field.copy_to_clipboard();
                        field.insert("", cx);
                    }
                    "copy" if input.readout && !input.secret && field.selection().is_empty() && !field.text().is_empty() => {
                        clipboard::write(ClipboardItem::new_string(field.text().to_owned()));
                    }
                    "copy" if !input.secret => field.copy_to_clipboard(),
                    "paste" => field.paste_from_clipboard(cx),
                    "select-all" => field.select_all_text(cx),
                    _ => return false,
                }
                true
            }),
        }
    }
}

pub(crate) fn is_input(node: &Node) -> bool {
    matches!(node.kind.as_str(), "Field" | "Editor")
}

fn single_line(node: &Node) -> bool {
    node.flag("secret") || (node.kind == "Field" && !node.flag("many_lines"))
}

impl Input {
    fn new(node: &Node, text: &str, readout: bool, cx: &mut Cx<Window>) -> Self {
        let key = node.key.clone();
        let secret = node.flag("secret");
        let child = if single_line(node) {
            let field = text_field(cx, |f| {
                let line = f.password(secret).secret(secret).with_text(text);
                if readout { line.font_size(20.).align(text_field::Align::Right) } else { line }
            });
            cx.subscribe(&field, move |w: &mut Window, event: &TextFieldEvent, cx| match event {
                TextFieldEvent::Changed => w.edited(&key, cx),
                TextFieldEvent::Entered => {
                    if readout {
                        w.controls.inputs.flash('=', cx);
                    }
                    w.invoke(&key, "enter", vec![], cx);
                }
                TextFieldEvent::Typed(text) => {
                    if readout && let Some(last) = text.chars().next_back() {
                        w.controls.inputs.flash(last, cx);
                    }
                }
            });
            ChildInput::Line(field)
        } else {
            let page = cx.new_view(|_| Page::new(text.into(), node.font_size(), false, node.callbacks.contains_key("change")).named(node.string("name")));
            cx.subscribe(&page, move |w: &mut Window, _: &Edited, cx| w.edited(&key, cx));
            ChildInput::Document(page)
        };
        Self { child, secret, readout, focus: false, pending: None, reveal: None }
    }

    fn enabled(&self, cx: &WindowCx) -> (bool, bool, bool, bool, bool, bool) {
        let (undo, redo, selected, editable, any) = match &self.child {
            ChildInput::Line(line) => {
                let f = line.read(cx);
                (f.can_undo(), f.can_redo(), !f.selection().is_empty(), f.enabled(), !f.text().is_empty())
            }
            ChildInput::Document(page) => {
                let p = page.read(cx);
                (p.can_undo(), p.can_redo(), !p.selection().is_empty(), p.editable, !p.text().is_empty())
            }
        };
        let cut = selected && !self.secret && editable;
        let copy = !self.secret && (selected || self.readout && any);
        let active = !self.child.composing(cx);
        (undo && active, redo && active, cut && active, copy && active, editable && active, any && active)
    }
}

impl ChildInput {
    fn dragging(&self, cx: &WindowCx) -> bool {
        match self {
            Self::Line(field) => field.read(cx).is_dragging(),
            Self::Document(doc) => doc.read(cx).is_dragging(),
        }
    }

    fn text<'a>(&self, cx: &'a WindowCx) -> &'a str {
        match self {
            Self::Line(line) => line.read(cx).text(),
            Self::Document(page) => page.read(cx).text(),
        }
    }

    fn focused(&self, cx: &WindowCx) -> bool {
        match self {
            Self::Line(line) => line.is_focused(cx),
            Self::Document(page) => page.is_focused(cx),
        }
    }

    fn composing(&self, cx: &WindowCx) -> bool {
        match self {
            Self::Line(line) => line.read(cx).is_composing(),
            Self::Document(page) => page.read(cx).composing(),
        }
    }
}
