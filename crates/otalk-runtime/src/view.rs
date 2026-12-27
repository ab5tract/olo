//! Native controls and the callbacks captured during a successful render.

mod breakdown;
mod composites;
pub(crate) mod data_table;
mod playfield;
pub(crate) mod rows;
mod stepper;
mod workspace;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use otalk_lang::{Span, emit::ElementUse, library::library, types::Type};
use serde::{Deserialize, Serialize};
use serde_json::Value as J;

use crate::value::Value;
use crate::vm::{Machine, Res, Vm, stop, too_much};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct View {
    pub nodes: Vec<Node>,
    pub revision: u64,
}

impl View {
    pub fn walk(&self) -> impl Iterator<Item = &Node> {
        let mut stack: Vec<_> = self.nodes.iter().rev().collect();
        std::iter::from_fn(move || {
            let n = stack.pop()?;
            stack.extend(n.children.iter().rev());
            Some(n)
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Node {
    pub kind: String,
    pub key: String,
    pub props: BTreeMap<String, J>,
    pub callbacks: BTreeMap<String, u64>,
    pub children: Vec<Node>,
    pub start: u32,
    pub end: u32,
    pub rules: Vec<String>,
}
impl Node {
    /// A secret field always uses the single-line password control.
    pub fn multiline(&self) -> bool {
        self.props.get("secret") != Some(&J::Bool(true)) && (self.kind == "Editor" || self.kind == "Field" && self.props.get("many_lines") == Some(&J::Bool(true)))
    }

    /// A Readout has one single-line field. The second value says whether
    /// the display is showing a result that typing a number replaces.
    pub fn readout_entry(&self) -> Option<(&Node, bool)> {
        let [field] = self.children.as_slice() else { return None };
        if self.kind != "Readout" || field.kind != "Field" || ["many_lines", "secret"].iter().any(|&key| field.props.get(key) == Some(&J::Bool(true))) {
            return None;
        }
        Some((field, self.props.get("selected") == Some(&J::Bool(true))))
    }

    pub fn starts_readout_number(c: char) -> bool {
        c.is_ascii_digit() || matches!(c, '.' | '(')
    }

    pub fn label(&self) -> &str {
        // A named reading or meter already announces its own caption.
        if matches!(self.kind.as_str(), "Property" | "Metric" | "Progress") && !self.props.contains_key("name") {
            return "";
        }
        // Announce the label once, on the field that accepts input.
        if self.kind == "Labeled"
            && self.callbacks.is_empty()
            && !self.props.contains_key("name")
            && self.children.iter().any(|child| {
                matches!(child.kind.as_str(), "Field" | "Editor" | "Stepper")
                    && child.props.get("name") == self.props.get("label")
                    && child.props.get("hidden") != Some(&J::Bool(true))
                    && child.props.get("away") != Some(&J::Bool(true))
            })
        {
            return "";
        }
        ["name", "label", "content", "title", "hint"].iter().find_map(|k| self.props.get(*k)?.as_str().filter(|s| !s.is_empty())).unwrap_or_default()
    }
    pub fn text(&self) -> &str {
        if self.props.get("secret") == Some(&J::Bool(true)) {
            return "";
        }
        ["value", "content", "text", "reading", "label", "title"].iter().find_map(|k| self.props.get(*k)?.as_str()).unwrap_or_default()
    }
}

pub type Ranges = HashMap<String, (Range<usize>, Range<usize>)>;

#[derive(Clone)]
pub struct Callback {
    pub function: Value,
    pub origin: Vec<Span>,
    pub target: Target,
}

#[derive(Clone)]
pub(crate) enum Target {
    Direct,
    Table(String),
    Count { from: i64, to: i64, live: bool },
    Step(i64),
}

fn callback_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
pub struct Builder {
    pub nodes: Vec<Node>,
    pub calls: HashMap<u64, Callback>,
    pub tables: data_table::Tables,
    stack: Vec<Node>,
    keys: HashSet<String>,
    parts: HashMap<(u16, String), usize>,
    sprites: playfield::Budget,
}

impl Builder {
    pub fn part(&mut self, own: u16) -> i64 {
        let key = self.stack.last().map(|n| n.key.clone()).unwrap_or_default();
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        let count = self.parts.entry((own, key)).or_default();
        count.hash(&mut hasher);
        *count += 1;
        hasher.finish() as i64
    }
    fn push(&mut self, mut node: Node, max: usize) -> Res<()> {
        if self.keys.len() >= max || self.stack.len() >= 64 {
            return too_much("The view exceeds the control limit.");
        }
        let in_field = self.stack.last().is_some_and(|parent| parent.kind == "Playfield");
        if in_field != (node.kind == "Sprite") {
            return stop(if in_field { "Only Sprite controls can go inside a Playfield." } else { "Put each Sprite directly inside a Playfield." });
        }
        if node.key.is_empty() {
            node.key = match self.stack.last() {
                Some(parent) => format!("{}/{}[{}]", parent.key, node.kind, parent.children.len()),
                None => format!("{}[{}]", node.kind, self.nodes.len()),
            };
        }
        if node.key.len() > 2048 {
            return too_much("The control ID is too long.");
        }
        if !self.keys.insert(node.key.clone()) {
            return stop("Two controls have the same ID.");
        }
        self.stack.push(node);
        Ok(())
    }
    fn inactive(&self) -> bool {
        self.stack.iter().any(|n| n.props.get("disabled") == Some(&J::Bool(true)) || n.props.get("away") == Some(&J::Bool(true)))
    }
    pub fn finish(self, revision: u64) -> Res<(View, HashMap<u64, Callback>)> {
        if !self.stack.is_empty() {
            return stop("The view has an unfinished container.");
        }
        Ok((View { nodes: self.nodes, revision }, self.calls))
    }
}

fn builder(vm: &mut Vm) -> Res<&mut Builder> {
    match vm.build.as_mut() {
        Some(b) => Ok(b),
        None => stop("Only a view can create controls."),
    }
}

fn check_identity(kind: &str, value: Option<&J>) -> Res<()> {
    // The identity can be a record ID from the store.
    if value.and_then(J::as_str).is_some_and(|id| id.len() > 512) {
        return stop(format!("Use at most 512 UTF-8 bytes for {kind}.identity."));
    }
    Ok(())
}

pub fn open(vm: &mut Vm, m: &mut Machine, _n: u32, used: &ElementUse, args: Vec<Value>) -> Res<()> {
    let element = &library().elements[used.element as usize];
    let span = m.at(&vm.program);
    let mut node = Node { kind: element.name.to_string(), start: span.start, end: span.end, rules: vm.lines(m).iter().map(|s| s.to_string()).collect(), ..Node::default() };
    vm.charge(256 + args.len() * 64)?;
    let mut handlers = vec![];
    let mut views = HashMap::new();
    let mut table = (node.kind == "DataTable").then(data_table::Input::default);
    for (idx, v) in used.args.iter().zip(args) {
        let arg = &element.args[*idx as usize];
        let name = arg.name.to_string();
        if let Some(input) = &mut table {
            let slot = match name.as_str() {
                "headings" => Some(&mut input.headings),
                "records" => Some(&mut input.records),
                "keys" => Some(&mut input.keys),
                "states" => Some(&mut input.states),
                "query" => Some(&mut input.query),
                "select" => Some(&mut input.select),
                _ => None,
            };
            if let Some(slot) = slot {
                *slot = v;
                continue;
            }
        }
        if let Value::Fn(_) = v {
            if matches!(&arg.ty,Type::Fn(_,out) if **out==Type::View) {
                views.insert(name, v);
            } else {
                handlers.push((name, v));
            }
        } else {
            node.props.insert(name, vm.encode(&v, &arg.ty)?);
        }
    }
    match node.kind.as_str() {
        "Playfield" => playfield::world(&node)?,
        "Sprite" => {
            let cells = builder(vm)?.sprites.sprite(&mut node)?;
            vm.spend(1 + cells)?;
        }
        "Breakdown" => breakdown::prepare(vm, &mut node, &handlers)?,
        "Trend" if node.props.get("samples").and_then(J::as_array).is_some_and(|values| values.len() > 4096) => {
            return stop("Keep at most 4096 samples in a Trend.");
        }
        "DayTrack" => {
            let Some(spans) = node.props.get("spans").and_then(J::as_array) else { return stop("Give DayTrack a list of DaySpan values.") };
            if spans.len() > 256 {
                return stop("Give DayTrack at most 256 spans.");
            }
            vm.spend(spans.len())?;
            for span in spans {
                let (Some(start), Some(end)) = (span.get("start").and_then(J::as_i64), span.get("end").and_then(J::as_i64)) else {
                    return stop("Give each DaySpan a start and an end in minutes.");
                };
                if !(0..=1440).contains(&start) || !(0..=1440).contains(&end) {
                    return stop("Use minutes from 0 to 1440 for both times in a DaySpan.");
                }
                if end <= start {
                    return stop("Each DaySpan must end after it starts.");
                }
                check_identity("DaySpan", span.get("identity"))?;
            }
        }
        "Rows" | "ItemList" if builder(vm)?.inactive() => {
            // A disabled parent rules out the whole list, including
            // actions on rows the worker hasn't rendered yet.
            vm.charge(64)?;
            node.props.insert("disabled".into(), true.into());
        }
        "ListItem" => {
            check_identity("ListItem", node.props.get("identity"))?;
            // A confirmation can disable an entire pane. Remember the
            // row's role and selection without publishing a callback.
            if handlers.iter().any(|(name, _)| matches!(name.as_str(), "press" | "double_press")) && (node.props.get("disabled") == Some(&J::Bool(true)) || builder(vm)?.inactive()) {
                vm.charge(2 * 64)?;
                node.props.insert("inactive_row".into(), true.into());
                node.props.insert("disabled".into(), true.into());
            }
        }
        "Bar" => {
            if let Some(steps) = node.props.get("steps").and_then(J::as_i64) {
                if !(2..=64).contains(&steps) {
                    return stop("Choose 2 to 64 steps for a Bar.");
                }
                if node.props.get("audio") == Some(&J::Bool(true)) {
                    return stop("Remove steps from a Bar with audio set to true.");
                }
            }
        }
        "Choices" => {
            if let Some(subjects) = node.props.get("subjects").and_then(J::as_array)
                && node.props.get("options").and_then(J::as_array).is_none_or(|options| options.len() != subjects.len())
            {
                return stop("Give Choices one subject for each option.");
            }
        }
        "Keypad" if !node.props.get("columns").and_then(J::as_u64).is_some_and(|n| (1..=12).contains(&n)) => {
            return stop("Choose 1 to 12 columns for a Keypad.");
        }
        _ => {}
    }
    if node.kind == "Progress" && handlers.iter().any(|(name, _)| name == "cancel") {
        node.props.insert("has_cancel".into(), J::Bool(true));
    }
    if let Some(input) = &mut table {
        node.props.insert("has_select".into(), (!input.select.is_none()).into());
        handlers.push(("pick".into(), std::mem::take(&mut input.select)));
    }
    if node.kind == "Labeled" && node.props.get("label").and_then(J::as_str).is_none_or(|label| label.trim().is_empty()) {
        return stop("Give `Labeled` a visible label.");
    }
    if matches!(node.kind.as_str(), "Field" | "Editor" | "Stepper")
        && node.props.get("name").and_then(J::as_str).is_none_or(str::is_empty)
        && let Some(parent) = builder(vm)?.stack.last().filter(|n| n.kind == "Labeled")
        && let Some(label) = parent.props.get("label").and_then(J::as_str)
    {
        let name = label.to_owned();
        vm.charge(2 * 64 + name.len())?;
        node.props.insert("name".into(), name.into());
        // A catalog may translate the parent after this view is built.
        // Preserve an explicit field name even when it matches the label.
        node.props.insert("inherited_name".into(), true.into());
    }
    // Native controls can supply labels of their own. A decorative
    // container also hides those descendants from the agent tree.
    if builder(vm)?.stack.last().is_some_and(|n| n.props.get("hidden") == Some(&J::Bool(true))) {
        vm.charge(64)?;
        node.props.insert("hidden".into(), true.into());
    }
    let count = if node.kind == "Stepper" {
        if let Some((name, _)) = handlers.iter_mut().find(|(name, _)| name == "edit") {
            vm.charge(64)?;
            *name = "change".into();
            node.props.insert("live".into(), true.into());
        }
        if builder(vm)?.stack.iter().any(|n| n.props.get("away") == Some(&J::Bool(true))) {
            vm.charge(64)?;
            node.props.insert("away".into(), true.into());
        }
        if !handlers.iter().any(|(name, _)| name == "change") {
            handlers.retain(|(name, _)| name != "enter");
        }
        if node.label().trim().is_empty() && node.props.get("hidden") != Some(&J::Bool(true)) {
            return stop("Give Stepper a name or put it inside Labeled.");
        }
        Some(stepper::Range::read(vm, &mut node)?)
    } else {
        None
    };
    node.key = node.props.get("id").or_else(|| node.props.get("key")).and_then(J::as_str).unwrap_or_default().to_owned();
    let limit = vm.limits.nodes;
    let origin = m.stack_spans(&vm.program);
    let b = builder(vm)?;
    b.push(node, limit)?;
    if !b.inactive() {
        for (name, function) in handlers {
            let id = callback_id();
            let parent = b.stack.last_mut().expect("open control");
            let target = match (name.as_str(), count) {
                ("pick", _) if table.is_some() => Target::Table(parent.key.clone()),
                ("change", Some(range)) => Target::Count { from: range.from, to: range.to, live: parent.props.get("live") == Some(&J::Bool(true)) },
                _ => Target::Direct,
            };
            b.calls.insert(id, Callback { function, origin: origin.clone(), target });
            parent.callbacks.insert(name, id);
        }
    }
    if let Some(range) = count {
        range.buttons(vm)?;
    }
    if element.name.as_ref() == "Breakdown" {
        breakdown::populate(vm)?;
    }
    if let Some(input) = table {
        input.populate(vm)?;
    }
    if !views.is_empty() {
        populate(vm, m, views)?;
    }
    Ok(())
}

// A heading and its cells share the same absolute column index, even
// when the viewport starts midway across a table with no rows.
fn open_column(vm: &mut Vm, key: String, column: usize) -> Res<()> {
    vm.charge(320 + 2 * key.len())?;
    let mut node = Node { kind: "Column".into(), key, ..Node::default() };
    node.props.insert("column".into(), column.into());
    let limit = vm.limits.nodes;
    builder(vm)?.push(node, limit)
}

fn populate(vm: &mut Vm, m: &mut Machine, views: HashMap<String, Value>) -> Res<()> {
    let parent = builder(vm)?.stack.last().expect("open control");
    let list = parent.kind == "Rows";
    let int = |name: &str| parent.props.get(name).and_then(J::as_u64).unwrap_or_default() as usize;
    let key = parent.key.clone();
    let rows = if list { int("count") } else { int("rows") };
    let cols = int("columns");
    let pos = int("bring").max(int("bring_row")).min(rows.saturating_sub(1));
    let height = parent.props.get("height").and_then(J::as_f64).unwrap_or(22.0).max(1.0);
    let visible = (vm.size.1 / height).ceil() as usize + 2;
    let start = if list { (pos + 1).saturating_sub(visible) } else { pos };
    let (mut yr, xr) = vm.visible.get(&key).cloned().unwrap_or((start..start.saturating_add(visible), 0..(vm.size.0 / 60.0).ceil() as usize + 2));
    if list {
        rows::prepare(vm, &key, &mut yr)?;
    }
    let columns = xr.start..xr.end.min(cols);
    let limit = vm.limits.nodes;
    if let Some(heading) = views.get("heading") {
        for col in columns.clone() {
            open_column(vm, format!("{key}/heading:{col}"), col)?;
            vm.call(m, heading, [Value::int(col as i64)])?;
            close(vm)?;
        }
    }
    for row in yr.start..yr.end.min(rows) {
        let mut group = Node { key: format!("{key}/row:{row}"), kind: "Row".into(), ..Node::default() };
        group.props.insert("row".into(), row.into());
        builder(vm)?.push(group, limit)?;
        if let Some(render) = views.get("row") {
            vm.call(m, render, [Value::int(row as i64)])?;
        } else if let Some(cell) = views.get("cell") {
            if let Some(side) = views.get("side") {
                vm.call(m, side, [Value::int(row as i64)])?;
            }
            for col in columns.clone() {
                open_column(vm, format!("{key}/cell:{row}:{col}"), col)?;
                vm.call(m, cell, [Value::int(row as i64), Value::int(col as i64)])?;
                close(vm)?;
            }
        }
        close(vm)?;
    }
    if let Some(over) = views.get("over") {
        vm.call(m, over, [])?;
    }
    Ok(())
}

pub fn close(vm: &mut Vm) -> Res<()> {
    let Some(mut node) = builder(vm)?.stack.pop() else { return stop("The view closed a missing container.") };
    composites::expand(vm, &mut node)?;
    if node.kind == "Workspace" {
        workspace::arrange(vm, &mut node)?;
    }
    let b = builder(vm)?;
    if let Some(parent) = b.stack.last_mut() {
        parent.children.push(node)
    } else {
        b.nodes.push(node)
    }
    Ok(())
}
