//! The check machine suspends at each simulated input. Inputs reach the same
//! callback table and event handlers that the window worker uses.

use std::collections::{BTreeMap, BTreeSet};

use otalk_lang::{Program, bindings::CheckOperation as Step, library::library, types::Type};
use serde_json::{Value as J, json};

use crate::{
    Node, Runtime, View,
    runtime::init,
    text,
    value::Value,
    vm::{Flow, Machine, Res, Vm, stop},
};

#[derive(Default)]
pub struct Record {
    pub sounds: i64,
    pub clipboard: Value,
    pub notices: Vec<String>,
    pub offers: Vec<String>,
}

#[derive(Default)]
pub struct Sandbox {
    pub files: BTreeMap<String, String>,
    pub selected: Vec<String>,
}

#[derive(Clone, Copy)]
enum Lookup {
    Key,
    Name,
    Value,
}

impl Lookup {
    fn select<I: Iterator>(self, position: usize, find: impl Fn(Lookup) -> I) -> Option<I::Item> {
        match self {
            Self::Name => named_first(find).nth(position),
            _ => find(self).nth(position),
        }
    }

    fn matches(self, node: &Node, name: &str) -> bool {
        if name.is_empty() {
            return false;
        }
        match self {
            Self::Key => node.key == name,
            // Two buttons can have the same caption and different accessible names.
            Self::Name => {
                node.key == name
                    || node.label() == name
                    || match node.kind.as_str() {
                        "Button" | "Check" | "Switch" | "CommandMenu" => node.props.get("label").and_then(J::as_str) == Some(name),
                        "Text" if node.callbacks.contains_key("press") || node.callbacks.contains_key("double_press") => node.props.get("content").and_then(J::as_str) == Some(name),
                        _ => false,
                    }
            }
            Self::Value => node.text() == name,
        }
    }
}

// Older checks can refer to a control by its current value. Try that
// only if no control of the requested kind has the given name or ID.
fn named_first<I: Iterator>(find: impl Fn(Lookup) -> I) -> impl Iterator<Item = I::Item> {
    let mut named = find(Lookup::Name).peekable();
    if named.peek().is_some() { named } else { find(Lookup::Value).peekable() }
}

fn visible(vm: &Vm) -> impl Iterator<Item = &Node> {
    vm.screen.visible_nodes()
}

fn visible_with<'a, C: Copy>(view: &'a View, initial: C, mut descend: impl FnMut(C, &'a Node) -> C) -> impl Iterator<Item = (&'a Node, C)> {
    let mut stack: Vec<_> = view.nodes.iter().rev().map(|n| (n, initial)).collect();
    std::iter::from_fn(move || {
        while let Some((n, parent)) = stack.pop() {
            if n.props.get("hidden") == Some(&J::Bool(true)) || n.props.get("away") == Some(&J::Bool(true)) {
                continue;
            }
            let context = descend(parent, n);
            stack.extend(n.children.iter().rev().map(|child| (child, context)));
            return Some((n, context));
        }
        None
    })
}

// Generated cells and items send their picks to the containing control.
#[derive(Clone, Copy)]
enum Hit<'a> {
    Cell { pick: u64, row: i64, column: i64 },
    Item(&'a Node),
    Stepper(&'a Node),
    Menu(&'a Node),
}

fn hit<'a>(parent: Option<Hit<'a>>, n: &'a Node) -> Option<Hit<'a>> {
    if n.kind == "Breakdown" && (n.callbacks.contains_key("select") || n.callbacks.contains_key("select_key")) {
        return Some(Hit::Item(n));
    }
    if n.kind == "Stepper" {
        return Some(Hit::Stepper(n));
    }
    if matches!(n.kind.as_str(), "Commands" | "CommandMenu" | "TabBar") {
        return Some(Hit::Menu(n));
    }
    if n.kind == "DataTable" {
        return Some(Hit::Cell { pick: *n.callbacks.get("pick")?, row: -1, column: -1 });
    }
    if let Some(Hit::Menu(menu)) = parent {
        // A tab bar can also contain ordinary buttons, such as Close.
        return n.menu_button(menu).then_some(Hit::Menu(menu));
    }
    let Some(Hit::Cell { pick, mut row, mut column }) = parent else { return parent };
    match n.kind.as_str() {
        "Row" => row = n.props.get("row")?.as_i64()?,
        "Column" => column = n.props.get("column")?.as_i64()?,
        _ => {}
    }
    Some(Hit::Cell { pick, row, column })
}

// Some controls keep their options in one property. Grouped Breakdown
// lists already publish their rows as individual controls.
fn options(n: &Node) -> &[J] {
    let key = match n.kind.as_str() {
        "ActivityBrowser" => "sections",
        "Breakdown" if n.children.is_empty() => "labels",
        "Choices" => "options",
        _ => return &[],
    };
    n.props.get(key).and_then(J::as_array).map_or(&[], Vec::as_slice)
}

fn matching_labels<'a>(labels: &'a [J], name: &'a str) -> impl Iterator<Item = usize> + 'a {
    labels.iter().enumerate().filter_map(move |(i, label)| (label.as_str() == Some(name)).then_some(i))
}

// The kit paints this label in the well. The control can have its own
// value, such as the number of matches in a filtered table.
fn empty_label(node: &Node) -> Option<&str> {
    let text = node.props.get("empty").and_then(J::as_str).unwrap_or_default();
    match node.kind.as_str() {
        "DataTable" if node.props.get("rows").and_then(J::as_u64) == Some(0) => Some(if text.is_empty() { "No matches" } else { text }),
        "Breakdown" if node.props.contains_key("sum") && node.children.is_empty() => Some(if text.trim().is_empty() { "No items" } else { text }),
        _ => None,
    }
}

/// Read a previously rendered view, including inside a collection predicate.
pub(crate) fn observe(vm: &Vm, name: Step, first: &str) -> Res {
    match name {
        Step::ScreenHas => Ok(Value::bool(
            visible(vm).any(|n| Lookup::Name.matches(n, first) || Lookup::Value.matches(n, first) || empty_label(n) == Some(first) || matching_labels(options(n), first).next().is_some()),
        )),
        Step::ScreenCount => {
            Ok(Value::int(visible(vm).map(|n| usize::from(Lookup::Name.matches(n, first) || empty_label(n) == Some(first)) + matching_labels(options(n), first).count()).sum::<usize>() as i64))
        }
        Step::ScreenValue | Step::ScreenText | Step::ScreenNumber => {
            let node = named_first(|by| visible(vm).filter(move |n| by.matches(n, first))).max_by_key(|n| n.props.contains_key("name"));
            let text = node.filter(|n| n.props.get("secret") != Some(&J::Bool(true))).map(Node::text).or_else(|| visible(vm).filter_map(empty_label).find(|label| *label == first));
            Ok(match name {
                Step::ScreenValue => text.map_or(Value::None, Value::text),
                Step::ScreenNumber => text.and_then(text::first_num).map_or(Value::None, Value::num),
                _ => Value::text(text.unwrap_or_default()),
            })
        }
        Step::ScreenChecked => {
            let hits = |by: Lookup| {
                visible(vm).filter_map(move |node| {
                    let named = by.matches(node, first);
                    let option = matches!(by, Lookup::Name) && matching_labels(options(node), first).next().is_some();
                    (named || option).then_some((node, named, option))
                })
            };
            let checked = named_first(hits).any(|(n, named, option)| {
                if n.kind == "ActivityBrowser" {
                    return option && n.props.get("section").and_then(J::as_str) == Some(first);
                }
                let selected = n.props.get(if n.kind == "Breakdown" { "selected" } else { "chosen" }).and_then(J::as_u64);
                (named && (n.props.get("on") == Some(&J::Bool(true)) || n.props.get("selected") == Some(&J::Bool(true))))
                    || selected.and_then(|i| options(n).get(i as usize)).and_then(J::as_str) == Some(first)
            });
            Ok(Value::bool(checked))
        }
        Step::ScreenNames => {
            let role = |kind: &str| first.is_empty() || kind.eq_ignore_ascii_case(first);
            let mut names = Vec::new();
            for n in visible(vm) {
                if (role(&n.kind) || n.props.get("role").and_then(J::as_str) == Some(first)) && !n.label().is_empty() {
                    names.push(Value::text(n.label()));
                }
                if role("ListItem") && n.kind == "Breakdown" {
                    names.extend(options(n).iter().filter_map(J::as_str).filter(|s| !s.is_empty()).map(Value::text));
                }
                if role("Label")
                    && let Some(label) = empty_label(n)
                {
                    names.push(Value::text(label));
                }
            }
            Ok(Value::list(names))
        }
        _ => stop("The check requested an unknown screen property."),
    }
}

impl Runtime {
    pub fn run_check(&mut self, index: usize) -> Res<()> {
        if !self.vm.host.isolated() || self.opened {
            return stop("A check needs a fresh isolated runtime.");
        }
        let Some(check) = self.vm.program.checks.get(index) else { return stop("That check does not exist.") };
        let mut m = Machine::for_check();
        self.vm.enter(&mut m, check.body, []);
        self.checking = true;
        self.vm.steps = self.vm.limits.steps;
        self.vm.made = 0;
        self.vm.record = Some(Record::default());
        let outcome = self.evaluate(&mut m);
        self.vm.record = None;
        self.focus.counts.clear();
        self.focus.steps.clear();
        self.focus.lists.clear();
        self.checking = false;
        self.cancel_tasks();
        outcome.map_err(|mut e| {
            if e.at == Default::default() {
                e.at = m.at(&self.vm.program);
            }
            e
        })
    }

    fn refresh_check(&mut self) -> Res<()> {
        self.render_shared(self.vm.size.0, self.vm.size.1, |_, _| Ok(()))?;
        if self.focus.counts.is_empty() {
            self.focus.update(&self.vm.screen);
        } else {
            self.vm.charge(self.focus.counts.values().map(|draft| draft.text.len()).sum())?;
            self.focus.replay(std::sync::Arc::make_mut(&mut self.vm.screen));
        }
        self.vm.refresh = false;
        Ok(())
    }

    fn evaluate(&mut self, m: &mut Machine) -> Res<()> {
        loop {
            match self.turn("check", |vm| vm.run(m, 0))? {
                Flow::Refresh => {
                    self.open()?;
                    self.advance(0)?;
                    self.refresh_check()?;
                }
                Flow::Done => return Ok(()),
                Flow::Wait(id, args) => {
                    let op = &library().entries[id as usize];
                    let Some(name) = op.check else { return stop("A check cannot await that task.") };
                    self.vm.note(format!("{} at byte {}", name.name(), m.at(&self.vm.program).start))?;
                    if !matches!(name, Step::SetTime | Step::Resize | Step::Dark | Step::PutFile | Step::ChooseNext | Step::ClipboardFill | Step::Note) {
                        self.open()?;
                        self.advance(0)?;
                    }
                    if self.vm.refresh && (matches!(name, Step::Click | Step::DoubleClick | Step::Fill | Step::Type | Step::Press | Step::Hold) || name.name().starts_with("screen.")) {
                        self.refresh_check()?;
                    }
                    let result = self.operation(name, &args)?;
                    if op.result != Type::Nothing {
                        self.vm.native_result(&result)?;
                        m.stack.push(result);
                    } else {
                        self.vm.refresh = true;
                    }
                }
            }
        }
    }

    fn operation(&mut self, name: Step, args: &[Value]) -> Res {
        let first = args.first().map_or("", Value::as_str);
        let second = args.get(1).map_or("", Value::as_str);
        let paths = || args[0].as_list().iter().map(|v| v.as_str().to_string()).collect::<Vec<_>>();
        let rec = || self.vm.record.as_ref().expect("isolated check");
        match name {
            Step::SetTime => self.set_clock(args[0].as_int()),
            Step::Resize => self.vm.size = (args[0].as_num(), args[1].as_num()),
            Step::Wait => self.advance(args[0].as_int())?,
            Step::AboutApp => self.event("about", &[])?,
            Step::Leave => {
                self.focus.finish_count();
                self.event("blur", &[])?;
            }
            Step::ComeBack => self.event("focus", &[])?,
            Step::Dark => self.vm.dark = args[0].as_bool(),
            Step::Note => {}
            Step::Restart => {
                self.event("close", &[])?;
                self.cancel_tasks();
                self.timers.clear();
                self.wake = None;
                self.focus = Default::default();
                self.opened = false;
                self.vm.tables = Default::default();
                self.turn("restart", |vm| {
                    vm.preparing = true;
                    init(vm, true)
                })?;
                self.open()?;
            }
            Step::Click | Step::DoubleClick => {
                let holding = args.get(2).map_or("", Value::as_str);
                if !holding.is_empty() {
                    self.key(holding, true)?;
                }
                let action = self.vm.screen.click(Lookup::Name, first, args[1].as_int(), name == Step::DoubleClick, &mut self.focus)?;
                self.perform(action)?;
                if !holding.is_empty() {
                    self.key(holding, false)?;
                }
            }
            Step::Fill => {
                let action = self.vm.screen.fill(Lookup::Name, first, second, &mut self.focus)?;
                self.perform(action)?;
            }
            Step::Type => {
                let Some((field, result)) = self.vm.screen.focused_input(&self.focus) else { return stop("The check needs a focused field.") };
                let prefix = if result && first.starts_with(Node::starts_readout_number) { "" } else { field.text() };
                let action = field.input(format!("{prefix}{first}"), &mut self.focus)?;
                self.perform(action)?;
            }
            Step::Press => {
                let count = args[1].as_int();
                if count < 0 {
                    return stop("Expected a nonnegative key count.");
                }
                self.vm.items(count as usize)?;
                // A Tab listener can change which controls the next press reaches.
                let repeated_tab = count > 1 && first.rsplit('+').next() == Some("Tab") && self.vm.program.ons.iter().any(|on| matches!(&*on.event, "key" | "key_up"));
                let mut original = None;
                for index in 0..count {
                    let (mut action, target) = self.vm.screen.resolve_key(&self.vm.program, first, true, &mut self.focus);
                    if count > 1
                        && let Some(node) = target
                    {
                        // A form can close after one press. Do not repeat the
                        // key on a new field or a different default button.
                        let (start, key) = original.get_or_insert_with(|| (node.start, node.key.clone()));
                        if node.start != *start || node.key != *key {
                            action.callback = None;
                        }
                    }
                    let refresh = index + 1 < count && (action.callback.is_some() || repeated_tab);
                    if self.perform(action)?.event.is_some() {
                        self.key(first, false)?;
                    }
                    if refresh {
                        // Resolve the next press against the new value and bounds.
                        self.refresh_check()?;
                    }
                }
            }
            Step::Hold => {
                let action = self.vm.screen.key_action(&self.vm.program, first, true, &mut self.focus);
                let release = self.perform(action)?.event.is_some();
                self.advance(args[1].as_int())?;
                if release {
                    self.key(first, false)?;
                }
            }
            Step::ScreenHas | Step::ScreenCount | Step::ScreenValue | Step::ScreenText | Step::ScreenNumber | Step::ScreenNames | Step::ScreenChecked => return observe(&self.vm, name, first),
            Step::PutFile => {
                self.vm.charge(first.len() + second.len())?;
                self.sandbox.files.insert(first.into(), second.into());
            }
            Step::FilesHas => return Ok(Value::bool(self.sandbox.files.contains_key(first))),
            Step::FilesText => return Ok(self.sandbox.files.get(first).cloned().map_or(Value::None, Value::text)),
            Step::ChooseNext => self.sandbox.selected = paths(),
            Step::OpensFile => self.event("open_file", &[J::from(first)])?,
            Step::DropFiles => {
                if !second.is_empty() {
                    return stop("This host can drop files only on the window.");
                }
                self.event("drop", &[J::from(paths())])?;
            }
            Step::ClipboardFill => self.vm.record.as_mut().expect("check").clipboard = args[0].clone(),
            Step::ClipboardNow => {
                let clip = rec().clipboard.clone();
                if !clip.is_none() {
                    return Ok(clip);
                }
                let Some(i) = self.vm.program.types.record("Clip") else { return stop("Missing clipboard type.") };
                return self.vm.decode(&json!({}), &Type::Record(i), 0);
            }
            Step::NoticesCount => return Ok(Value::int(rec().notices.iter().filter(|n| first.is_empty() || n.as_str() == first).count() as i64)),
            Step::SoundsCount => return Ok(Value::int(rec().sounds)),
            Step::OffersAsked => return Ok(Value::int(rec().offers.iter().filter(|n| n.as_str() == first).count() as i64)),
            Step::OffersValue => return Ok(Value::json(&self.offer(first, &[])?, 0)),
            Step::OffersUse => {
                let params = args[1].as_list().iter().map(|v| J::from(v.as_str())).collect::<Vec<_>>();
                self.offer(first, &params)?;
            }
        }
        Ok(Value::None)
    }

    fn perform(&mut self, mut action: InputAction) -> Res<InputAction> {
        if !self.focus.counts.is_empty() {
            let mut focus = std::mem::take(&mut self.focus);
            let before = self.vm.screen.clone();
            let result = action.commit_counts(&before, &mut focus, |id, value| {
                self.invoke(id, &[value.into()])?;
                self.render(self.vm.size.0, self.vm.size.1)
            });
            self.focus = focus;
            result?;
        }
        if let Some((event, value)) = &action.event {
            self.event(event, std::slice::from_ref(value))?;
        }
        if let Some((id, args)) = &action.callback {
            self.invoke(*id, args)?;
        }
        Ok(action)
    }

    pub fn key(&mut self, combination: &str, down: bool) -> Res<()> {
        if down && !self.checking {
            self.focus.update(&self.vm.screen);
        }
        let action = self.vm.screen.key_action(&self.vm.program, combination, down, &mut self.focus);
        if !down
            && self.focus.target.is_some()
            && let Some((_, args)) = &action.event
            && let Some(name) = args["name"].as_str()
            && !self.vm.keys.contains(name)
        {
            return Ok(());
        }
        self.perform(action).map(drop)
    }
}

/// Checks and previews track keyboard focus independently of app state.
/// A new focus request takes effect once. A later click can move it again.
#[derive(Default)]
pub struct InputFocus {
    target: Option<FocusTarget>,
    menu: Option<Box<ChoiceMenu>>,
    requests: BTreeSet<FieldKey>,
    counts: BTreeMap<FieldKey, CountDraft>,
    steps: BTreeMap<String, DraftStep>,
    lists: BTreeMap<String, ListCursor>,
}

// A generated position can belong to different fields in conditional branches.
type FieldKey = (String, Option<(u32, u32)>);

struct CountDraft {
    text: String,
    invalid: bool,
}

struct DraftStep {
    field: FieldKey,
    change: u64,
    next: i64,
}

// The menu keeps the choices it opened with. Confirming an old menu
// must not apply its index to a replacement list.
struct ChoiceMenu {
    key: String,
    caption: String,
    options: Vec<J>,
    chosen: usize,
    highlight: usize,
}

enum FocusTarget {
    Field(FieldKey),
    Clear(FieldKey),
    Control { key: String, kind: String },
    List(String),
}

impl FocusTarget {
    fn key(&self) -> &str {
        match self {
            Self::Field((key, _)) | Self::Clear((key, _)) | Self::Control { key, .. } | Self::List(key) => key,
        }
    }
}

// A grouped list keeps its own cursor while the keyboard visits
// other controls. The app owns the selection, even after a sort.
struct ListCursor {
    row: String,
    selected: Option<String>,
    present: bool,
}

fn selected_row(list: &Node) -> Option<&Node> {
    list.children.get(list.props.get("bring_row")?.as_u64()? as usize)
}

impl InputFocus {
    fn sync_list(&mut self, node: &Node) {
        let selected = selected_row(node);
        if let Some(cursor) = self.lists.get_mut(&node.key)
            && cursor.selected.as_ref() == selected.map(|n| &n.key)
            && node.children.iter().any(|n| n.key == cursor.row)
        {
            cursor.present = true;
        } else if let Some(item) = selected.or_else(|| node.children.iter().find(|n| n.kind == "ListItem")) {
            let cursor = ListCursor { row: item.key.clone(), selected: selected.map(|n| n.key.clone()), present: true };
            self.lists.insert(node.key.clone(), cursor);
        }
    }

    /// A wider range can admit a draft that the app has never received.
    /// Take the step from the visible number using this frame's handler.
    pub fn draft_step(&mut self, button: &str) -> Option<InputAction> {
        let step = self.steps.remove(button)?;
        self.menu = None;
        self.counts.remove(&step.field);
        self.target = Some(FocusTarget::Field(step.field));
        Some(InputAction::invoke(step.change, vec![step.next.into()]))
    }

    /// Dismiss a popup when the keyboard leaves the window. Keep invalid
    /// entries when the keyboard leaves a live count.
    pub fn finish_count(&mut self) {
        self.menu = None;
        self.counts.retain(|_, draft| draft.invalid);
    }

    /// A direct preview command has already passed callback validation.
    pub fn command_applied(&mut self, node: &Node, action: &str, args: &[J]) {
        self.finish_count();
        if node.live_count() && action == "change" {
            if matches!(args, [J::Null]) {
                self.counts.insert(node.field_key(), CountDraft { text: String::new(), invalid: true });
            } else {
                self.counts.remove(&node.field_key());
            }
        }
    }

    /// Apply local count edits to a fresh check or preview. Each render
    /// keeps its own callback IDs and the app keeps the last valid integer.
    pub fn replay(&mut self, view: &mut View) {
        self.update(view);
        if self.counts.is_empty() {
            return;
        }
        self.counts.retain(|key, draft| draft.invalid || matches!(&self.target, Some(FocusTarget::Field(target)) if key == target));
        let mut stack: Vec<_> = view.nodes.iter_mut().collect();
        while let Some(node) = stack.pop() {
            if node.live_count()
                && let Some(draft) = self.counts.get(&node.field_key())
            {
                node.props.insert("reading".into(), J::String(draft.text.clone()));
                let count = node.parse_count(&draft.text);
                if count.is_none() {
                    node.callbacks.remove("enter");
                }
                let field = node.field_key();
                let change = node.callbacks["change"];
                let values = count.map(|value| {
                    let step = node.props["step"].as_i64().unwrap_or(1);
                    [value.saturating_sub(step).max(node.props["from"].as_i64().unwrap_or(0)), value.saturating_add(step).min(node.props["to"].as_i64().unwrap_or(value))]
                });
                for (index, button) in node.children.iter_mut().enumerate() {
                    let next = values.and_then(|values| values.get(index).copied());
                    if next == count {
                        button.callbacks.remove("press");
                        button.props.insert("disabled".into(), J::Bool(true));
                    } else if (draft.invalid || count != node.props["value"].as_i64())
                        && let Some(next) = next
                    {
                        button.props.remove("disabled");
                        self.steps.insert(button.key.clone(), DraftStep { field: field.clone(), change, next });
                    }
                }
            }
            stack.extend(node.children.iter_mut());
        }
    }

    /// Keep the same control across renders unless it disappeared,
    /// became unavailable or an input asked for focus.
    pub fn update(&mut self, view: &View) {
        // Button callbacks belong to one frame, even if the last step
        // cleared the final draft and the new frame needs no overlay.
        self.steps.clear();
        let mut requests = BTreeSet::new();
        let mut next = None;
        let mut found = false;
        for node in view.tab_stops() {
            if matches!(node.kind.as_str(), "Field" | "Editor" | "Stepper") {
                if node.props.get("focus") == Some(&J::Bool(true)) {
                    let key = node.field_key();
                    if !self.requests.contains(&key) {
                        next = Some(FocusTarget::Field(key.clone()));
                    }
                    requests.insert(key);
                }
                found |= matches!(&self.target, Some(FocusTarget::Field(key)) if node.matches_field(key))
                    || matches!(&self.target, Some(FocusTarget::Clear(key)) if node.matches_field(key) && node.can_clear());
            } else if node.kind == "Breakdown" {
                if !node.children.is_empty() {
                    self.sync_list(node);
                }
                found |= matches!(&self.target, Some(FocusTarget::List(key)) if *key == node.key);
            } else if let Some(FocusTarget::Control { key, kind }) = &self.target {
                found |= *key == node.key && *kind == node.kind;
            }
        }
        self.lists.retain(|_, cursor| std::mem::take(&mut cursor.present));
        self.requests = requests;
        if !found || next.is_some() {
            self.target = next;
        }
    }
}

/// An input resolved against the same view that supplied the callback IDs.
#[derive(Default)]
pub struct InputAction {
    /// Window listeners see an unclaimed key before the default button does.
    pub event: Option<(&'static str, J)>,
    pub callback: Option<(u64, Vec<J>)>,
    commit: Commit,
}

#[derive(Default)]
enum Commit {
    #[default]
    Callback,
    Shortcut,
    FocusedCount,
}

impl InputAction {
    /// Resolve a direct preview command against the current callback table.
    pub fn invoke(id: u64, args: Vec<J>) -> Self {
        Self { callback: Some((id, args)), ..Self::default() }
    }

    /// A new range can make a rejected spelling valid. Submit that edit
    /// before Save or Enter. Every submission replaces the callback table.
    pub fn commit_counts(&mut self, before: &View, focus: &mut InputFocus, mut send: impl FnMut(u64, i64) -> Res<View>) -> Res<()> {
        if focus.counts.is_empty() || (self.callback.is_none() && matches!(self.commit, Commit::Callback)) {
            return Ok(());
        }
        let source = if let Some((callback, _)) = &self.callback {
            let Some((node, hit, name)) = visible_with(before, None, hit).find_map(|(node, hit)| node.callbacks.iter().find(|(_, id)| *id == callback).map(|(name, _)| (node, hit, name))) else {
                return Ok(());
            };
            // Editing text leaves other drafts alone. A step already
            // submits the displayed count plus the step.
            if (name == "change" && matches!(node.kind.as_str(), "Field" | "Editor")) || (matches!(hit, Some(Hit::Stepper(_))) && name != "enter") {
                return Ok(());
            }
            Some((node, name, hit))
        } else {
            None
        };
        let mut latest: Option<View> = None;
        // Hiding a field from screen readers takes it out of the Tab
        // order. Save still includes edits made while it was visible.
        for field in before.walk() {
            if !field.live_count() || (matches!(self.commit, Commit::FocusedCount) && !matches!(&focus.target, Some(FocusTarget::Field(key)) if field.matches_field(key))) {
                continue;
            }
            let key = field.field_key();
            let Some(draft) = focus.counts.get(&key).filter(|d| d.invalid) else { continue };
            let Some(value) = field.parse_count(&draft.text) else { continue };
            let current = match &latest {
                None => field,
                Some(view) => {
                    let Some(n) = view.walk().find(|n| field.same_control(n) && n.live_count() && n.parse_count(&draft.text) == Some(value)) else {
                        // A previous edit removed this field or changed its bounds.
                        // Save and both halves of a shortcut depend on every edit.
                        self.callback = None;
                        self.event = None;
                        continue;
                    };
                    n
                }
            };
            if current.props["value"].as_i64() == Some(value) {
                focus.counts.remove(&key);
            } else {
                let mut view = send(current.callbacks["change"], value)?;
                focus.counts.remove(&key);
                focus.replay(&mut view);
                latest = Some(view);
            }
        }
        if let (Some(view), Some((node, name, hit)), Some((id, args))) = (latest, source, &mut self.callback) {
            let current = match hit {
                Some(Hit::Menu(parent)) if node.kind == "Button" && matches!(name.as_str(), "press" | "double_press") => parent.menu_item(&view, node, name),
                _ => node.in_view(&view),
            };
            if let Some(current) = current.filter(|n| node.keeps_pick(n, name, args)).and_then(|n| n.callbacks.get(name)) {
                *id = *current;
            } else {
                self.callback = None;
            }
        }
        Ok(())
    }
}

impl View {
    /// Controls that a check or an agent can read and address.
    pub fn visible_nodes(&self) -> impl Iterator<Item = &Node> {
        visible_with(self, (), |_, _| ()).map(|(node, _)| node)
    }

    /// Click a visible control by its key, even if another control has that caption.
    pub fn click_key(&self, key: &str, focus: &mut InputFocus) -> Res<InputAction> {
        self.click(Lookup::Key, key, 1, false, focus)
    }

    fn click(&self, lookup: Lookup, name: &str, at: i64, double: bool, focus: &mut InputFocus) -> Res<InputAction> {
        if at <= 0 {
            return stop("Click positions start at one.");
        }
        let press = if double { "double_press" } else { "press" };
        let steps = &focus.steps;
        let selected = lookup.select((at - 1) as usize, |by| {
            visible_with(self, None, hit).flat_map(move |(n, hit)| {
                let clickable = match n.kind.as_str() {
                    "ActivityBrowser" => false,
                    "DataTable" | "Breakdown" | "Choices" => n.callbacks.contains_key(press),
                    "Field" | "Editor" | "Stepper" => n.callbacks.contains_key("change"),
                    "Text" if matches!(hit, Some(Hit::Cell { .. })) => true,
                    "ListItem" if matches!(hit, Some(Hit::Item(_))) => true,
                    _ => !n.callbacks.is_empty() || steps.contains_key(&n.key),
                };
                // Each matching option occupies a click position before
                // the next control. Disabled options occupy none.
                let select = if n.kind == "Breakdown" { "select" } else { "change" };
                let labels = if matches!(by, Lookup::Name) && n.callbacks.contains_key(select) { options(n) } else { &[] };
                let mut choices = matching_labels(labels, name).peekable();
                let control = (clickable && by.matches(n, name) && choices.peek().is_none()).then_some((n, hit, None));
                choices.map(move |i| (n, hit, Some(i))).chain(control)
            })
        });
        let Some((n, hit, choice)) = selected else { return stop("The check could not find an enabled control to click.") };
        focus.menu = None;
        if !double && let Some(action) = focus.draft_step(&n.key) {
            return Ok(action);
        }
        if !n.live_count() {
            focus.finish_count();
        }
        if let Some(Hit::Item(list)) = hit
            && let Some((event, argument)) = list.breakdown_pick(n)
        {
            if let Some(cursor) = focus.lists.get_mut(&list.key) {
                cursor.row.clone_from(&n.key);
            }
            focus.target = Some(FocusTarget::List(list.key.clone()));
            return Ok(InputAction::invoke(list.callbacks[event], vec![argument]));
        }
        if n.kind == "Text"
            && let Some(Hit::Cell { pick, row, column }) = hit
        {
            return Ok(InputAction::invoke(
                pick,
                vec![json!({"phase":"end","row":row,"column":column,"from_row":row,"from_column":column,
                "shift":false,"ctrl":false,"right":false,"twice":double})],
            ));
        }
        if let Some(Hit::Stepper(parent)) = hit {
            focus.target = Some(FocusTarget::Field(parent.field_key()));
        }
        if matches!(n.kind.as_str(), "Field" | "Editor" | "Stepper") {
            focus.target = Some(FocusTarget::Field(n.field_key()));
            return Ok(InputAction::default());
        }
        let (event, args) = if let Some(index) = choice {
            match n.kind.as_str() {
                "ActivityBrowser" => ("change", vec![J::from(name)]),
                "Breakdown" => ("select", vec![J::from(index)]),
                "Choices" if n.props.get("chosen").and_then(J::as_u64) == Some(index as u64) => return Ok(InputAction::default()),
                _ => ("change", vec![J::from(index)]),
            }
        } else if matches!(n.kind.as_str(), "Check" | "Switch") {
            ("change", vec![J::Bool(n.props.get("on") != Some(&J::Bool(true)))])
        } else {
            (press, vec![])
        };
        let Some(id) = n.callbacks.get(event).copied() else { return stop("That control does not handle this click.") };
        Ok(InputAction::invoke(id, args))
    }

    /// Commit a field or count by its exact key and leave the keyboard there.
    pub fn fill_key(&self, key: &str, text: &str, focus: &mut InputFocus) -> Res<InputAction> {
        self.fill(Lookup::Key, key, text, focus)
    }

    fn fill(&self, lookup: Lookup, name: &str, text: &str, focus: &mut InputFocus) -> Res<InputAction> {
        let node = lookup.select(0, |by| self.inputs().filter(move |(n, _)| by.matches(n, name)));
        let Some((n, _)) = node else { return stop("The check could not find the field.") };
        let action = n.input(text.to_owned(), focus)?;
        focus.menu = None;
        focus.target = Some(FocusTarget::Field(n.field_key()));
        Ok(action)
    }

    fn inputs(&self) -> impl Iterator<Item = (&Node, bool)> {
        visible_with(self, false, |result, n| result || n.readout_entry().is_some_and(|(_, selected)| selected)).filter(|(n, _)| matches!(n.kind.as_str(), "Field" | "Editor" | "Stepper"))
    }

    fn focused_input(&self, focus: &InputFocus) -> Option<(&Node, bool)> {
        let FocusTarget::Field(key) = focus.target.as_ref()? else { return None };
        self.inputs().find(|(n, _)| n.matches_field(key) && n.callbacks.contains_key("change"))
    }

    fn tab_stops(&self) -> impl Iterator<Item = &Node> {
        // A count owns its two step buttons. Popup commands and generated
        // list rows also share their parent's place in the Tab order.
        visible_with(self, None, |parent, n| parent.or_else(|| matches!(n.kind.as_str(), "Stepper" | "Commands" | "CommandMenu" | "Breakdown").then_some(n)))
            .filter_map(|(n, owner)| (owner.is_none_or(|o| o.key == n.key) && n.tab_stop()).then_some(n))
    }

    fn tab(&self, focus: &mut InputFocus, back: bool) {
        // Clear belongs to the field but has its own place in the Tab order.
        let stops: Vec<_> = self.tab_stops().flat_map(|n| std::iter::once((n, false)).chain(n.can_clear().then_some((n, true)))).collect();
        if stops.is_empty() {
            return;
        }
        let current = focus.target.as_ref().and_then(|target| stops.iter().position(|(n, clear)| n.key == target.key() && *clear == matches!(target, FocusTarget::Clear(_))));
        let (next, clear) = stops[match (current, back) {
            (Some(i), false) => (i + 1) % stops.len(),
            (Some(i), true) => (i + stops.len() - 1) % stops.len(),
            (None, false) => 0,
            (None, true) => stops.len() - 1,
        }];
        if current.is_some() && stops.len() == 1 {
            return;
        }
        focus.finish_count();
        focus.target = Some(match next.kind.as_str() {
            "Field" if clear => FocusTarget::Clear(next.field_key()),
            "Field" | "Editor" | "Stepper" => FocusTarget::Field(next.field_key()),
            "Breakdown" => FocusTarget::List(next.key.clone()),
            _ => FocusTarget::Control { key: next.key.clone(), kind: next.kind.clone() },
        });
    }

    // An open menu takes the keyboard before the window and its default
    // button. Up and Down wrap. Only Enter or Space confirms a choice.
    fn menu_key(&self, focus: &mut InputFocus, key: &str) -> Option<(InputAction, Option<&Node>)> {
        let menu = focus.menu.as_mut()?;
        let mut action = InputAction::default();
        let mut target = None;
        let count = menu.options.len();
        match key {
            "Up" | "up" => menu.highlight = (menu.highlight + count - 1) % count,
            "Down" | "down" => menu.highlight = (menu.highlight + 1) % count,
            "Escape" | "Left" | "left" => focus.menu = None,
            "Enter" | "Space" => {
                target = self.tab_stops().find(|n| n.kind == "Choices" && n.key == menu.key);
                if let Some(n) = target
                    && n.label() == menu.caption
                    && n.chosen() == menu.chosen
                    && options(n) == menu.options
                    && menu.highlight != menu.chosen
                {
                    action = InputAction::invoke(n.callbacks["change"], vec![menu.highlight.into()]);
                }
                focus.menu = None;
            }
            _ => {}
        }
        Some((action, target))
    }

    fn control_key(&self, focus: &mut InputFocus, key: &str, plain: bool) -> Option<(InputAction, &Node)> {
        let target = focus.target.as_ref()?;
        if plain
            && key == "Space"
            && let FocusTarget::Clear(id) = target
        {
            let n = self.tab_stops().find(|n| n.matches_field(id) && n.can_clear())?;
            focus.target = Some(FocusTarget::Field(n.field_key()));
            return Some((InputAction::invoke(n.callbacks["change"], vec!["".into()]), n));
        }
        let FocusTarget::Control { key: id, kind } = target else { return None };
        if !matches!(kind.as_str(), "Slider" | "Choices") {
            return None;
        }
        let n = self.tab_stops().find(|n| n.key == *id && n.kind == *kind)?;
        if plain && key == "Space" && n.kind == "Choices" && n.uses_menu() {
            let chosen = n.chosen();
            let options = options(n);
            focus.menu = Some(Box::new(ChoiceMenu { key: n.key.clone(), caption: n.label().into(), options: options.to_vec(), chosen, highlight: chosen.min(options.len() - 1) }));
            return Some((InputAction::default(), n));
        }
        Some((n.arrow(key)?, n))
    }

    fn list_key(&self, focus: &mut InputFocus, command: &str, modifiers: &[&str]) -> Option<(InputAction, &Node)> {
        let FocusTarget::List(key) = focus.target.as_ref()? else { return None };
        let list = self.visible_nodes().find(|n| n.key == *key && n.kind == "Breakdown")?;
        let compact = !list.props.contains_key("sum");
        if !modifiers.iter().all(|m| m.eq_ignore_ascii_case("shift") || (compact && m.eq_ignore_ascii_case("ctrl"))) {
            return None;
        }
        // Compact byte lists submit on every arrow, even at a limit.
        if compact {
            let last = options(list).len().checked_sub(1)?;
            let index = list.props.get("selected").and_then(J::as_u64).map_or(0, |n| (n as usize).min(last));
            let next = match command {
                "up" | "Up" => index.saturating_sub(1),
                "down" | "Down" => (index + 1).min(last),
                "Home" => 0,
                "End" => last,
                _ => return None,
            };
            return Some((InputAction::invoke(*list.callbacks.get("select")?, vec![next.into()]), list));
        }
        if !list.callbacks.contains_key("select") && !list.callbacks.contains_key("select_key") {
            // A read-only list scrolls without making a selection.
            return matches!(command, "up" | "Up" | "down" | "Down" | "Home" | "End" | "PageUp" | "PageDown").then_some((InputAction::default(), list));
        }
        let row = &mut focus.lists.get_mut(key)?.row;
        let i = list.children.iter().position(|n| n.key == *row)?;
        let items = || list.children.iter().enumerate().filter(|(_, n)| n.kind == "ListItem");
        let destination = match command {
            "up" | "Up" => items().rfind(|(index, _)| *index < i),
            "down" | "Down" => items().find(|(index, _)| *index > i),
            "Home" => items().next(),
            "End" => items().next_back(),
            "Enter" | "Space" => {
                let (event, arg) = list.breakdown_pick(&list.children[i])?;
                return Some((InputAction::invoke(list.callbacks[event], vec![arg]), &list.children[i]));
            }
            _ => return None,
        };
        if let Some((_, item)) = destination {
            row.clone_from(&item.key);
        }
        Some((InputAction::default(), list))
    }

    /// Resolve the field's shortcut before handing the key to the window.
    pub fn key_action(&self, program: &Program, combination: &str, down: bool, focus: &mut InputFocus) -> InputAction {
        self.resolve_key(program, combination, down, focus).0
    }

    fn resolve_key(&self, program: &Program, combination: &str, down: bool, focus: &mut InputFocus) -> (InputAction, Option<&Node>) {
        let mut parts = combination.split('+').collect::<Vec<_>>();
        let key = parts.pop().unwrap_or_default();
        let name = if key.len() == 1 { key.to_ascii_lowercase() } else { key.into() };
        if down && let Some(result) = self.menu_key(focus, key) {
            return result;
        }
        let mut target = None;
        let mods = |name: &str| parts.iter().any(|p| p.eq_ignore_ascii_case(name));
        let listens = || program.ons.iter().any(|on| &*on.event == "key") || program.calls("keys.down");
        let shortcut = down && (mods("ctrl") || mods("super")) && !matches!(key, "Ctrl" | "Shift" | "Alt" | "Super") && listens();
        if shortcut {
            focus.finish_count();
        }
        // A game captures these keys before any control except a text input.
        let editing = matches!(focus.target, Some(FocusTarget::Field(_)));
        let captured = down
            && parts.is_empty()
            && matches!(key, "Space" | "Enter" | "Up" | "Down" | "Left" | "Right")
            && !editing
            && listens()
            && visible_with(self, (), |_, _| ()).any(|(n, _)| n.kind == "Playfield");
        if down
            && !captured
            && let Some((action, node)) = self.control_key(focus, key, parts.is_empty())
        {
            return (action, Some(node));
        }
        if down
            && !captured
            && let Some((action, item)) = self.list_key(focus, key, &parts)
        {
            return (action, Some(item));
        }
        if down && !captured && parts.iter().all(|part| part.eq_ignore_ascii_case("shift")) {
            if key == "Tab" {
                // The window also receives Tab before the kit moves focus.
                self.tab(focus, !parts.is_empty());
            }
            if parts.is_empty()
                && matches!(key, "Enter" | "Space")
                && let Some(FocusTarget::Control { key: id, kind }) = &focus.target
                && let Some(node) = self.tab_stops().find(|n| n.key == *id && n.kind == *kind)
                && let Some(action) = node.activation(key)
            {
                return (action, Some(node));
            }
            let input = self.focused_input(focus);
            if key == "Space"
                && let Some((field, _)) = input
            {
                // A preview has already removed the contents of secret fields.
                if field.props.get("secret") == Some(&J::Bool(true)) {
                    return (InputAction::default(), Some(field));
                }
                if let Ok(action) = field.input(format!("{} ", field.text()), focus) {
                    return (action, Some(field));
                }
            }
            if key == "Enter"
                && let Some((field, _)) = input
                && field.multiline()
            {
                let previous = field.props.get("text").and_then(J::as_str).unwrap_or_default();
                return (InputAction::invoke(field.callbacks["change"], vec![format!("{previous}\n").into()]), Some(field));
            }
            if parts.is_empty()
                && let Some((field, _)) = input
            {
                if field.live_count() && matches!(key, "Enter" | "up" | "down" | "Up" | "Down") {
                    focus.finish_count();
                }
                if field.kind == "Stepper" && matches!(key, "up" | "down" | "Up" | "Down") {
                    let index = usize::from(key.eq_ignore_ascii_case("up"));
                    if let Some(action) = field.children.get(index).and_then(|button| focus.draft_step(&button.key)) {
                        return (action, Some(field));
                    }
                    let button = field.children.get(index).and_then(|button| button.callbacks.get("press"));
                    // At the limit the button is disabled. The arrow
                    // still finishes a newly valid edit in this field.
                    let action = button.map_or_else(|| InputAction { commit: Commit::FocusedCount, ..InputAction::default() }, |&id| InputAction::invoke(id, vec![]));
                    return (action, Some(field));
                }
                if matches!(key, "Enter" | "Escape")
                    && let Some(id) = field.callbacks.get(if key == "Enter" { "enter" } else { "escape" })
                {
                    return (InputAction::invoke(*id, vec![]), Some(field));
                }
                if key == "Enter" && field.kind == "Stepper" {
                    return (InputAction { commit: Commit::FocusedCount, ..InputAction::default() }, Some(field));
                }
            }
            if parts.is_empty() && key == "Enter" {
                target = self.default_button();
            }
        }
        let args = json!({"name":name,"shift":mods("shift"),"ctrl":mods("ctrl"),"alt":mods("alt"),
            "super":mods("super"),"again":false,"text":if key.len()==1 {key} else {""}});
        let callback = target.and_then(Node::press_action).map(|id| (id, vec![]));
        // An entry suppresses releases for presses the window never saw.
        let event = if down && editing && !listens() { None } else { Some((if down { "key" } else { "key_up" }, args)) };
        let commit = if shortcut { Commit::Shortcut } else { Commit::Callback };
        (InputAction { event, callback, commit }, target)
    }

    fn default_button(&self) -> Option<&Node> {
        self.tab_stops().find(|n| n.kind == "Button" && n.props.get("kind").and_then(J::as_str) == Some("main"))
    }
}

impl Node {
    fn can_clear(&self) -> bool {
        self.kind == "Field" && self.props.get("search") == Some(&J::Bool(true)) && !self.multiline() && !self.text().is_empty() && self.callbacks.contains_key("change")
    }

    fn chosen(&self) -> usize {
        self.props.get("chosen").and_then(J::as_u64).unwrap_or_default() as usize
    }

    // Checks know the preferred presentation. Only the kit can measure
    // the labels and fold segments into a menu when the window narrows.
    fn uses_menu(&self) -> bool {
        match self.props.get("presentation").and_then(J::as_str) {
            Some("menu") => true,
            Some("segments") => false,
            _ => options(self).len() > 4,
        }
    }

    // The kit consumes these keys even at a limit. It calls change only
    // when the value moves, using the current frame's range and step.
    fn arrow(&self, key: &str) -> Option<InputAction> {
        let next = match self.kind.as_str() {
            "Slider" => {
                let parameter = |key: &str| self.props.get(key)?.as_f64().map(|n| (n as f32).clamp(f32::MIN / 2., f32::MAX / 2.));
                let lo = parameter("from").unwrap_or(0.);
                let hi = parameter("to").unwrap_or(1.).max(lo);
                let value = parameter("value").unwrap_or(lo);
                let step = parameter("step").filter(|s| *s > 0.).unwrap_or((hi - lo) / 100.);
                let to = match key {
                    "Left" | "left" | "Down" | "down" => value - step,
                    "Right" | "right" | "Up" | "up" => value + step,
                    "Home" | "home" => lo,
                    "End" | "end" => hi,
                    _ => return None,
                }
                .clamp(lo, hi);
                (to != value).then(|| J::from(to))
            }
            "Choices" if !self.uses_menu() => {
                let chosen = self.chosen();
                let last = options(self).len() - 1;
                let to = match key {
                    "Left" | "left" | "Up" | "up" => chosen.saturating_sub(1).min(last),
                    "Right" | "right" | "Down" | "down" => chosen + usize::from(chosen < last),
                    "Home" | "home" => 0,
                    "End" | "end" => last,
                    _ => return None,
                };
                (to != chosen).then(|| J::from(to))
            }
            _ => return None,
        };
        Some(next.map_or_else(InputAction::default, |value| InputAction::invoke(self.callbacks["change"], vec![value])))
    }

    fn menu_caption(&self) -> &str {
        self.props.get("label").and_then(J::as_str).filter(|s| !s.is_empty()).unwrap_or_else(|| self.label())
    }

    fn menu_button(&self, parent: &Node) -> bool {
        self.kind == "Button" && (parent.kind != "TabBar" || self.props.contains_key("selected"))
    }

    fn active_tab(&self) -> Option<&str> {
        if self.kind != "TabBar" {
            return None;
        }
        self.children.iter().find(|n| n.kind == "Button" && n.props.get("away") != Some(&J::Bool(true)) && n.props.get("selected") == Some(&J::Bool(true))).map(|n| n.key.as_str())
    }

    fn menu_item<'a>(&self, view: &'a View, item: &Node, action: &str) -> Option<&'a Node> {
        let menu = self.in_view(view)?;
        if menu.menu_caption() != self.menu_caption() || menu.active_tab() != self.active_tab() || menu.props.get("disabled") == Some(&J::Bool(true)) {
            return None;
        }
        let selected = |n: &Node| n.props.get("selected") == Some(&J::Bool(true));
        menu.children.iter().find(|n| {
            item.same_control(n)
                && n.menu_button(menu)
                && !["disabled", "away", "hidden"].iter().any(|&key| n.props.get(key) == Some(&J::Bool(true)))
                && item.menu_caption() == n.menu_caption()
                && selected(item) == selected(n)
                && ["press", "double_press"].into_iter().find(|name| n.callbacks.contains_key(*name)) == Some(action)
        })
    }

    // Committing a count can replace the options or reorder the rows
    // while keeping the control and its callback at the same source span.
    fn keeps_pick(&self, current: &Node, event: &str, args: &[J]) -> bool {
        let index = || usize::try_from(args.first()?.as_u64()?).ok();
        let at = |name: &str, i: usize| self.props.get(name)?.get(i);
        let unchanged = |name: &str, i: usize| at(name, i) == current.props.get(name).and_then(|values| values.get(i));
        match (self.kind.as_str(), event) {
            ("Choices", "change") => index().is_some_and(|i| i < options(self).len()) && self.label() == current.label() && self.chosen() == current.chosen() && options(self) == options(current),
            ("Breakdown", "select_key") => {
                args.first().is_some_and(|key| key.is_string() && [self, current].iter().all(|node| node.props.get("keys").and_then(J::as_array).is_some_and(|keys| keys.contains(key))))
            }
            ("Breakdown", "select") => index().is_some_and(|i| at("labels", i).is_some() && ["labels", "amounts", "groups", "keys"].iter().all(|name| unchanged(name, i))),
            ("DataTable", "pick") => self.props.get("order_revision").is_some_and(|revision| revision.is_u64() && current.props.get("order_revision") == Some(revision)),
            (_, "choose") => index().is_some_and(|i| at("context", i).is_some_and(J::is_string) && unchanged("context", i)),
            _ => true,
        }
    }

    fn in_view<'a>(&self, view: &'a View) -> Option<&'a Node> {
        view.visible_nodes().find(|n| self.same_control(n))
    }

    fn same_control(&self, n: &Node) -> bool {
        n.key == self.key && n.kind == self.kind && n.start == self.start && n.end == self.end
    }

    fn tab_stop(&self) -> bool {
        let handles = |event: &str| self.callbacks.contains_key(event);
        match self.kind.as_str() {
            "Field" | "Editor" | "Stepper" | "Check" | "Switch" | "Slider" => handles("change"),
            "Choices" => handles("change") && !options(self).is_empty(),
            "CommandMenu" => self.children.iter().any(|n| n.kind == "Button" && n.props.get("hidden") != Some(&J::Bool(true)) && n.tab_stop()),
            "Breakdown" if self.props.contains_key("sum") => !self.children.is_empty() && self.props.get("disabled") != Some(&J::Bool(true)),
            "Breakdown" => handles("select") && !options(self).is_empty(),
            _ => self.press_action().is_some(),
        }
    }

    fn press_action(&self) -> Option<u64> {
        self.callbacks.get("press").or_else(|| self.callbacks.get("double_press")).copied()
    }

    fn activation(&self, key: &str) -> Option<InputAction> {
        // Space clicks the focused kit control. Enter reaches the window
        // default unless a row or another custom control takes it first.
        match self.kind.as_str() {
            "Button" | "Check" | "Switch" | "CommandMenu" if key == "Enter" => return None,
            "Check" | "Switch" => return Some(InputAction::invoke(self.callbacks["change"], vec![J::Bool(self.props.get("on") != Some(&J::Bool(true)))])),
            "CommandMenu" => return Some(InputAction::default()),
            _ => {}
        }
        let action = if key == "Enter" { self.callbacks.get("double_press").copied().or_else(|| self.press_action()) } else { self.press_action() };
        action.map(|id| InputAction::invoke(id, vec![]))
    }

    fn live_count(&self) -> bool {
        self.kind == "Stepper" && self.props.get("live") == Some(&J::Bool(true)) && self.callbacks.contains_key("change")
    }

    fn field_origin(&self) -> Option<(u32, u32)> {
        let named = self.props.get("id").or_else(|| self.props.get("key")).and_then(J::as_str).is_some_and(|s| !s.is_empty());
        (!named).then_some((self.start, self.end))
    }

    fn field_key(&self) -> FieldKey {
        (self.key.clone(), self.field_origin())
    }

    fn matches_field(&self, key: &FieldKey) -> bool {
        self.key == key.0 && self.field_origin() == key.1
    }

    fn parse_count(&self, text: &str) -> Option<i64> {
        let integer = |key: &str| self.props.get(key)?.as_i64();
        let value = text.trim().parse().ok()?;
        (integer("from")?..=integer("to")?).contains(&value).then_some(value)
    }

    fn input(&self, text: String, focus: &mut InputFocus) -> Res<InputAction> {
        let Some(&id) = self.callbacks.get("change") else { return stop("That field is read-only.") };
        if self.kind == "Stepper" {
            let integer = |key: &str| self.props.get(key).and_then(J::as_i64);
            let count = self.parse_count(&text);
            if self.live_count() {
                let key = self.field_key();
                let previous = if focus.counts.get(&key).is_some_and(|draft| draft.invalid) { None } else { self.parse_count(self.text()) };
                if count.is_some_and(|value| value.to_string() == text) {
                    focus.counts.remove(&key);
                } else {
                    focus.counts.insert(key, CountDraft { text, invalid: count.is_none() });
                }
                // Correcting an invalid entry can restore the previous number.
                // Compare the two spellings by their value and validity.
                if count == previous {
                    return Ok(InputAction::default());
                }
            } else if count.is_none() || count == integer("value") {
                return Ok(InputAction::default());
            }
            return Ok(InputAction::invoke(id, vec![count.map_or(J::Null, J::from)]));
        }
        Ok(InputAction::invoke(id, vec![J::String(text)]))
    }
}
