//! The check machine suspends at each simulated input. Inputs reach the same
//! callback table and event handlers that the window worker uses.

use std::collections::BTreeMap;

use otalk_lang::{bindings::CheckOperation as Step, library::library, types::Type};
use serde_json::{Value as J, json};

use crate::{
    Node, Runtime,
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

fn named(node: &Node, name: &str) -> bool {
    !name.is_empty() && (node.label() == name || node.text() == name || node.key == name)
}

fn visible(vm: &Vm) -> impl Iterator<Item = &Node> {
    visible_with(vm, (), |_, _| ()).map(|(node, _)| node)
}

fn visible_with<C: Copy>(vm: &Vm, initial: C, mut descend: impl FnMut(C, &Node) -> C) -> impl Iterator<Item = (&Node, C)> {
    let mut stack: Vec<_> = vm.screen.nodes.iter().rev().map(|n| (n, initial)).collect();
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

// The native grid sends one pick to the table. Recreate that hit from
// the generated row and column so cells need no individual handlers.
#[derive(Clone, Copy)]
struct Cell {
    pick: u64,
    row: i64,
    column: i64,
}

fn cell(parent: Option<Cell>, n: &Node) -> Option<Cell> {
    if n.kind == "DataTable" {
        return Some(Cell { pick: *n.callbacks.get("pick")?, row: -1, column: -1 });
    }
    let mut at = parent?;
    match n.kind.as_str() {
        "Row" => at.row = n.props.get("row")?.as_i64()?,
        "Column" => at.column = n.props.get("column")?.as_i64()?,
        _ => {}
    }
    Some(at)
}

fn choice(n: &Node, name: &str) -> Option<usize> {
    let key = match n.kind.as_str() {
        "ActivityBrowser" => "sections",
        "Breakdown" => "labels",
        _ => "options",
    };
    n.props.get(key)?.as_array()?.iter().position(|j| j.as_str() == Some(name))
}

/// Read a previously rendered view, including inside a collection predicate.
pub(crate) fn observe(vm: &Vm, name: Step, first: &str) -> Res {
    match name {
        Step::ScreenHas => Ok(Value::bool(visible(vm).any(|n| named(n, first) || choice(n, first).is_some()))),
        Step::ScreenCount => Ok(Value::int(visible(vm).filter(|n| n.label() == first).count() as i64)),
        Step::ScreenValue | Step::ScreenText | Step::ScreenNumber => {
            let node = visible(vm).filter(|n| named(n, first)).max_by_key(|n| n.props.contains_key("name"));
            let text = node.filter(|n| n.props.get("secret") != Some(&J::Bool(true))).map(Node::text);
            Ok(match name {
                Step::ScreenValue => text.map_or(Value::None, Value::text),
                Step::ScreenNumber => text.and_then(text::first_num).map_or(Value::None, Value::num),
                _ => Value::text(text.unwrap_or_default()),
            })
        }
        Step::ScreenChecked => {
            let checked = visible(vm).any(|n| {
                if n.kind == "ActivityBrowser" {
                    return n.props.get("section").and_then(J::as_str) == Some(first) && choice(n, first).is_some();
                }
                (named(n, first) && (n.props.get("on") == Some(&J::Bool(true)) || n.props.get("selected") == Some(&J::Bool(true))))
                    || choice(n, first).is_some_and(|i| n.props.get(if n.kind == "Breakdown" { "selected" } else { "chosen" }) == Some(&J::from(i)))
            });
            Ok(Value::bool(checked))
        }
        Step::ScreenNames => {
            let names = visible(vm)
                .filter(|n| first.is_empty() || n.kind.eq_ignore_ascii_case(first) || n.props.get("role").and_then(J::as_str) == Some(first))
                .map(Node::label)
                .filter(|s| !s.is_empty())
                .map(Value::text)
                .collect();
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
        self.checking = false;
        self.cancel_tasks();
        outcome.map_err(|mut e| {
            if e.at == Default::default() {
                e.at = m.at(&self.vm.program);
            }
            e
        })
    }

    fn evaluate(&mut self, m: &mut Machine) -> Res<()> {
        loop {
            match self.turn("check", |vm| vm.run(m, 0))? {
                Flow::Refresh => {
                    self.open()?;
                    self.advance(0)?;
                    self.render_shared(self.vm.size.0, self.vm.size.1, |_, _| Ok(()))?;
                    self.vm.refresh = false;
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
                        self.render_shared(self.vm.size.0, self.vm.size.1, |_, _| Ok(()))?;
                        self.vm.refresh = false;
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
            Step::Leave => self.event("blur", &[])?,
            Step::ComeBack => self.event("focus", &[])?,
            Step::Dark => self.vm.dark = args[0].as_bool(),
            Step::Note => {}
            Step::Restart => {
                self.event("close", &[])?;
                self.cancel_tasks();
                self.timers.clear();
                self.wake = None;
                self.focus = None;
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
                self.click(first, args[1].as_int(), name == Step::DoubleClick)?;
                if !holding.is_empty() {
                    self.key(holding, false)?;
                }
            }
            Step::Fill => {
                let node = visible(&self.vm).find(|n| named(n, first) && matches!(n.kind.as_str(), "Field" | "Editor"));
                let Some(n) = node else { return stop("The check could not find the field.") };
                self.focus = Some(n.key.clone());
                self.input(second, false)?;
            }
            Step::Type => self.input(first, true)?,
            Step::Press => {
                let count = args[1].as_int();
                if count < 0 {
                    return stop("Expected a nonnegative key count.");
                }
                self.vm.items(count as usize)?;
                for _ in 0..count {
                    self.key(first, true)?;
                    self.key(first, false)?;
                }
            }
            Step::Hold => {
                self.key(first, true)?;
                self.advance(args[1].as_int())?;
                self.key(first, false)?;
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

    fn click(&mut self, name: &str, at: i64, double: bool) -> Res<()> {
        if at <= 0 {
            return stop("Click positions start at one.");
        }
        let press = if double { "double_press" } else { "press" };
        let selected = visible_with(&self.vm, None, cell)
            .filter(|(n, cell)| {
                let clickable = match n.kind.as_str() {
                    "ActivityBrowser" => return n.callbacks.contains_key("change") && choice(n, name).is_some(),
                    // The table's pick handler belongs to its cells and
                    // headings. Its row count can match one of their labels.
                    "DataTable" => n.callbacks.contains_key(press),
                    "Field" | "Editor" => true,
                    "Text" if cell.is_some() => true,
                    _ => !n.callbacks.is_empty(),
                };
                (clickable && named(n, name)) || choice(n, name).is_some()
            })
            .nth((at - 1) as usize);
        let Some((n, cell)) = selected else { return stop("The check could not find an enabled control to click.") };
        if n.kind == "Text"
            && let Some(Cell { pick, row, column }) = cell
        {
            return self.invoke(
                pick,
                &[json!({"phase":"end","row":row,"column":column,"from_row":row,"from_column":column,
                "shift":false,"ctrl":false,"right":false,"twice":double})],
            );
        }
        if matches!(n.kind.as_str(), "Field" | "Editor") {
            self.focus = Some(n.key.clone());
            return Ok(());
        }
        let (event, args) = if let Some(index) = choice(n, name) {
            match n.kind.as_str() {
                "ActivityBrowser" => ("change", vec![J::from(name)]),
                "Breakdown" => ("select", vec![J::from(index)]),
                _ => ("change", vec![J::from(index)]),
            }
        } else if matches!(n.kind.as_str(), "Check" | "Switch") {
            ("change", vec![J::Bool(n.props.get("on") != Some(&J::Bool(true)))])
        } else {
            (press, vec![])
        };
        let Some(id) = n.callbacks.get(event).copied() else { return stop("That control does not handle this click.") };
        self.invoke(id, &args)
    }

    fn input(&mut self, typed: &str, append: bool) -> Res<()> {
        let field = visible(&self.vm).find(|n| self.focus.as_ref() == Some(&n.key)).or_else(|| visible(&self.vm).find(|n| n.props.get("focus") == Some(&J::Bool(true))));
        let Some(n) = field else { return stop("The check needs a focused field.") };
        let Some(id) = n.callbacks.get("change").copied() else { return stop("That field is read-only.") };
        let mut text = if append { n.text().to_string() } else { String::new() };
        text.push_str(typed);
        self.invoke(id, &[J::String(text)])
    }

    pub fn key(&mut self, combination: &str, down: bool) -> Res<()> {
        let mut parts = combination.split('+').collect::<Vec<_>>();
        let key = parts.pop().unwrap_or_default();
        let name = if key.len() == 1 { key.to_ascii_lowercase() } else { key.into() };
        if down && parts.is_empty() && matches!(key, "Enter" | "Escape") {
            let callback = visible(&self.vm).find(|n| self.focus.as_ref() == Some(&n.key)).and_then(|n| n.callbacks.get(if key == "Enter" { "enter" } else { "escape" })).copied();
            if let Some(id) = callback {
                return self.invoke(id, &[]);
            }
        }
        let mods = |name: &str| parts.iter().any(|p| p.eq_ignore_ascii_case(name));
        let args = json!({"name":name,"shift":mods("shift"),"ctrl":mods("ctrl"),"alt":mods("alt"),
            "super":mods("super"),"again":false,"text":if key.len()==1 {key} else {""}});
        self.event(if down { "key" } else { "key_up" }, &[args])
    }
}
