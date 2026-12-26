//! Native input identity outlasts a VM render. The revision of the latest
//! local edit protects text typed while a worker was answering.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use olo_kit::{
    Child, Cx, Element, IntoElement as _, Menu, ParentElement as _, Styled as _, TextInput as _, View as _, WindowCx, div, style, undo,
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
pub(crate) struct Inputs(HashMap<String, Input>);

pub(crate) enum ChildInput {
    Line(Child<TextField>),
    Document(Child<Page>),
}

struct Input {
    child: ChildInput,
    secret: bool,
    focus: bool,
    reveal: Option<u64>,
    pending: Option<u64>,
}

impl Inputs {
    pub(crate) fn update(&mut self, view: &View, saved: Option<&Snapshot>, serial: u64, cx: &mut Cx<Window>) {
        let present: HashSet<_> = view.walk().filter(|n| is_input(n)).map(|n| n.key.as_str()).collect();
        self.0.retain(|key, input| {
            // A successful change can remove the field that sent it.
            if input.pending.is_some_and(|n| n <= serial) {
                input.pending = None;
            }
            input.pending.is_some() || present.contains(key.as_str())
        });
        for node in view.walk().filter(|n| is_input(n)) {
            let secret = node.flag("secret");
            let field = single_line(node);
            let saved = saved.and_then(|s| s.inputs.get(&node.key)).filter(|_| !secret);
            let text = saved.and_then(|s| s.draft.as_deref()).unwrap_or_else(|| node.string("text"));
            let input = self.0.entry(node.key.clone()).or_insert_with(|| Input::new(node, text, cx));
            if input.secret != secret || matches!(input.child, ChildInput::Line(_)) != field {
                *input = Input::new(node, text, cx);
            }
            let editable = node.callbacks.contains_key("change");
            let focus = node.flag("focus");
            let ask = (focus && !input.focus) || saved.is_some_and(|s| s.focused);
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
                        if input.pending.is_none() && !f.is_composing() && f.text() != text {
                            f.set_text(text, cx);
                        }
                        f.set_name(node.string("name").to_owned(), cx);
                        f.set_font(node.flag("mono").then(|| style::mono_font(olo_kit::FontWeight::NORMAL)), node.font_size(), cx);
                        f.set_keeps_enter(node.callbacks.contains_key("enter"));
                        f.set_hint(node.string("hint").to_owned(), cx);
                        f.set_enabled(editable, cx);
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

    pub(crate) fn failed(&mut self, serial: u64) {
        for input in self.0.values_mut() {
            if input.pending == Some(serial) {
                input.pending = Some(u64::MAX);
            }
        }
    }

    pub(crate) fn changed(&mut self, key: &str, serial: u64, cx: &WindowCx) -> Option<usize> {
        let input = self.0.get_mut(key)?;
        input.pending = Some(serial);
        Some(input.child.text(cx).len())
    }

    pub(crate) fn pending(&self, key: &str, serial: u64, secret: bool, cx: &WindowCx) -> Option<String> {
        let input = self.0.get(key)?;
        (input.secret == secret && input.pending == Some(serial) && !input.child.composing(cx)).then(|| input.child.text(cx).to_owned())
    }

    pub(crate) fn composing(&self, cx: &WindowCx) -> bool {
        self.0.values().any(|i| i.child.composing(cx))
    }

    pub(crate) fn dragging(&self, cx: &WindowCx) -> bool {
        self.0.values().any(|i| i.child.dragging(cx))
    }

    pub(crate) fn cancel_drags(&self, cx: &mut WindowCx) {
        for input in self.0.values() {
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
        self.0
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

    pub(crate) fn draw(&self, node: &Node, cx: &WindowCx) -> Element {
        match &self.0[&node.key].child {
            ChildInput::Line(line) if node.flag("bare") => div().min_w_0().child(line),
            ChildInput::Line(line) => TextControl::new(cx, line).into_element(),
            ChildInput::Document(doc) => div().min_h_0().min_w_0().child(doc),
        }
    }

    fn focused(&self, cx: &WindowCx) -> Option<&Input> {
        self.0.values().find(|i| i.child.focused(cx))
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
    fn new(node: &Node, text: &str, cx: &mut Cx<Window>) -> Self {
        let key = node.key.clone();
        let secret = node.flag("secret");
        let child = if single_line(node) {
            let field = text_field(cx, |f| f.password(secret).secret(secret).with_text(text));
            cx.subscribe(&field, move |w: &mut Window, event: &TextFieldEvent, cx| match event {
                TextFieldEvent::Changed => w.edited(&key, cx),
                TextFieldEvent::Entered => w.invoke(&key, "enter", vec![], cx),
                TextFieldEvent::Typed(_) => {}
            });
            ChildInput::Line(field)
        } else {
            let page = cx.new_view(|_| Page::new(text.into(), node.font_size(), false, node.callbacks.contains_key("change")).named(node.string("name")));
            cx.subscribe(&page, move |w: &mut Window, _: &Edited, cx| w.edited(&key, cx));
            ChildInput::Document(page)
        };
        Self { child, secret, focus: false, pending: None, reveal: None }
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
        let copy = selected && !self.secret;
        let active = !self.child.composing(cx);
        (undo && active, redo && active, copy && editable && active, copy && active, editable && active, any && active)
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
