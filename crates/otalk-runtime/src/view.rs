//! Native controls and the callbacks captured during a successful render.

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
    pub fn label(&self) -> &str {
        ["name", "label", "content", "title", "hint"].iter().find_map(|k| self.props.get(*k)?.as_str().filter(|s| !s.is_empty())).unwrap_or_default()
    }
    pub fn text(&self) -> &str {
        if self.props.get("secret") == Some(&J::Bool(true)) {
            return "";
        }
        ["value", "content", "text", "label", "title"].iter().find_map(|k| self.props.get(*k)?.as_str()).unwrap_or_default()
    }
}

pub type Ranges = HashMap<String, (Range<usize>, Range<usize>)>;

#[derive(Clone)]
pub struct Callback {
    pub function: Value,
    pub origin: Vec<Span>,
}

#[derive(Default)]
pub struct Builder {
    pub nodes: Vec<Node>,
    pub calls: HashMap<u64, Callback>,
    stack: Vec<Node>,
    keys: HashSet<String>,
    parts: HashMap<(u16, String), usize>,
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

pub fn open(vm: &mut Vm, m: &mut Machine, _n: u32, used: &ElementUse, args: Vec<Value>) -> Res<()> {
    let element = &library().elements[used.element as usize];
    let span = m.at(&vm.program);
    let mut node = Node { kind: element.name.to_string(), start: span.start, end: span.end, rules: vm.lines(m).iter().map(|s| s.to_string()).collect(), ..Node::default() };
    vm.charge(256 + args.len() * 64)?;
    let mut handlers = vec![];
    let mut views = HashMap::new();
    for (idx, v) in used.args.iter().zip(args) {
        let arg = &element.args[*idx as usize];
        let name = arg.name.to_string();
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
    node.key = node.props.get("id").or_else(|| node.props.get("key")).and_then(J::as_str).unwrap_or_default().to_owned();
    let limit = vm.limits.nodes;
    let origin = m.stack_spans(&vm.program);
    let b = builder(vm)?;
    b.push(node, limit)?;
    if !b.inactive() {
        for (name, function) in handlers {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            b.calls.insert(id, Callback { function, origin: origin.clone() });
            b.stack.last_mut().expect("open control").callbacks.insert(name, id);
        }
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
    let int = |name: &str| parent.props.get(name).and_then(J::as_u64).unwrap_or_default() as usize;
    let key = parent.key.clone();
    let rows = if parent.kind == "Rows" { int("count") } else { int("rows") };
    let cols = int("columns");
    let pos = int("bring").max(int("bring_row")).min(rows.saturating_sub(1));
    let height = parent.props.get("height").and_then(J::as_f64).unwrap_or(22.0).max(1.0);
    let visible = (vm.size.1 / height).ceil() as usize + 2;
    let (yr, xr) = vm.visible.get(&key).cloned().unwrap_or((pos..pos.saturating_add(visible), 0..(vm.size.0 / 60.0).ceil() as usize + 2));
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
    let b = builder(vm)?;
    let Some(node) = b.stack.pop() else { return stop("The view closed a missing container.") };
    if let Some(parent) = b.stack.last_mut() {
        parent.children.push(node)
    } else {
        b.nodes.push(node)
    }
    Ok(())
}
