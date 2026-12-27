//! Each message runs against one revision. Only a successful message can
//! publish a view, start a task or commit writes in the host.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Instant;

use jiff::tz::TimeZone;
use otalk_lang::{
    Program, Span,
    ast::Sort,
    check::{Choices, GlobalKind, Setting},
    types::Type,
};
use serde_json::{Value as J, json};

use crate::host::{Cause, Files, Host, Isolated};
use crate::json::empty;
use crate::rng::Rng;
use crate::source::TYPED;
use crate::time;
use crate::value::{Value, Weight};
use crate::view::{Builder, Callback, View, data_table::Tables};
use crate::vm::{Limits, Machine, Res, Vm, stop, too_much};

/// A runtime belongs to one window worker. Pass only descriptions and control
/// messages between this worker and the native window looper.
pub struct Runtime {
    pub(crate) vm: Vm,
    pub(crate) revision: u64,
    pub(crate) opened: bool,
    pub(crate) zone: TimeZone,
    pub(crate) files: Option<Box<dyn Files>>,
    pub(crate) tasks: Vec<Task>,
    pub(crate) timers: Vec<Timer>,
    pub(crate) wake: Option<i64>,
    callbacks: HashMap<u64, Callback>,
    pub(crate) startup: crate::WindowStart,
    imported: bool,
    updated: bool,
    removed: BTreeMap<String, (J, J)>,
    retained: Vec<usize>,
    offered: bool,
    pub(crate) checking: bool,
    pub(crate) focus: Option<String>,
    pub(crate) sandbox: crate::checks::Sandbox,
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.abort_window();
    }
}

pub(crate) struct Task {
    pub machine: Machine,
    pub at: i64,
    pub revision: u64,
    pub origin: Vec<Span>,
}
#[derive(Clone, Copy)]
pub(crate) struct Timer {
    pub index: usize,
    pub at: i64,
    pub every: i64,
}

fn revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn validate(program: &Program, host: &dyn Host) -> Res<()> {
    if program.validate().is_err() {
        return stop("Invalid bytecode. Recompile this app.");
    }
    host.validate(program).or_else(stop)
}

fn timezone(name: &str) -> Res<TimeZone> {
    TimeZone::get(name).or_else(|_| stop("Unknown time zone."))
}

impl Runtime {
    pub fn new(program: Arc<Program>) -> Res<Self> {
        Self::with_host(program, Box::new(Isolated))
    }

    pub fn with_host(program: Arc<Program>, host: Box<dyn Host>) -> Res<Self> {
        Self::configured(program, host, 0, 0, "UTC")
    }

    pub fn configured(program: Arc<Program>, host: Box<dyn Host>, clock: i64, seed: u64, zone: &str) -> Res<Self> {
        Self::configured_with_cancel(program, host, clock, seed, zone, Arc::default())
    }

    pub fn configured_with_cancel(program: Arc<Program>, mut host: Box<dyn Host>, clock: i64, seed: u64, zone: &str, cancel: Arc<AtomicBool>) -> Res<Self> {
        if cancel.load(Ordering::Acquire) {
            return stop("The action was cancelled.");
        }
        host.set_cancel(cancel.clone());
        validate(&program, host.as_ref())?;
        let mut runtime = Self::new_without_init(program);
        runtime.vm.cancel = cancel;
        runtime.vm.host = host;
        runtime.zone = timezone(zone)?;
        runtime.set_seed(seed);
        runtime.set_clock(clock);
        runtime.transact("initial values", false, |vm| init(vm, false))?;
        Ok(runtime)
    }

    pub fn program(&self) -> &Arc<Program> {
        &self.vm.program
    }
    pub fn set_cancel(&mut self, cancel: Arc<AtomicBool>) {
        self.vm.host.set_cancel(cancel.clone());
        self.vm.cancel = cancel
    }
    pub fn on_refresh(&mut self, notify: Arc<dyn Fn() + Send + Sync>) {
        self.vm.host.on_refresh(notify);
    }
    pub fn set_limits(&mut self, limits: Limits) {
        self.vm.limits = limits
    }
    pub fn set_deadline(&mut self, deadline: Instant) {
        self.vm.deadline = Some(deadline)
    }
    pub fn set_files(&mut self, files: Box<dyn Files>) {
        self.files = Some(files)
    }
    pub fn set_seed(&mut self, seed: u64) {
        self.vm.rng = Rng::new(seed)
    }
    pub fn set_timezone(&mut self, zone: &str) -> Res<()> {
        self.zone = timezone(zone)?;
        Ok(())
    }
    /// Set the clock without firing alarms. Waiting tasks keep the same delay.
    pub fn set_clock(&mut self, millis: i64) {
        let delta = millis.saturating_sub(self.vm.now);
        self.vm.now = millis;
        self.wake = self.wake.map(|at| at.saturating_add(delta));
        for t in &mut self.timers {
            t.at = t.at.saturating_add(delta);
        }
        for t in &mut self.tasks {
            t.at = t.at.saturating_add(delta);
        }
        self.vm.host.clock(millis);
    }
    pub fn clock(&self) -> i64 {
        self.vm.now
    }
    pub fn set_theme(&mut self, dark: bool, colors: BTreeMap<String, u32>) {
        self.vm.dark = dark;
        self.vm.colors = colors;
    }
    pub fn set_visible(&mut self, key: &str, rows: Range<usize>, columns: Range<usize>) {
        self.vm.visible.insert(key.to_owned(), (rows, columns));
    }
    pub fn visible_ranges(&self) -> &crate::view::Ranges {
        &self.vm.visible
    }
    pub fn take_trace(&mut self) -> Vec<String> {
        std::mem::take(&mut self.vm.trace)
    }
    pub fn last_view(&self) -> &View {
        &self.vm.screen
    }

    /// Snapshot only the roots. Arc-backed collections split on the first write.
    pub(crate) fn turn<T>(&mut self, from: &str, run: impl FnOnce(&mut Vm) -> Res<T>) -> Res<T> {
        self.transact(from, true, run)
    }

    fn transact<T>(&mut self, from: &str, persist: bool, run: impl FnOnce(&mut Vm) -> Res<T>) -> Res<T> {
        self.counting(from, persist, |vm, _| run(vm)).map(|(out, _)| out)
    }

    /// A suspended task adds its own stack here before the host commits.
    /// Keep the same accounting until its reply has joined that stack.
    pub(crate) fn counting<T>(&mut self, from: &str, persist: bool, run: impl FnOnce(&mut Vm, &mut Weight) -> Res<T>) -> Res<(T, Weight)> {
        static ACTION: AtomicU64 = AtomicU64::new(1);
        let vm = &mut self.vm;
        vm.tones.clear();
        time::use_zone(self.zone.clone());
        vm.interrupt()?;
        if !self.checking {
            vm.steps = vm.limits.steps;
            vm.made = 0;
        }
        vm.cause = Cause { action: ACTION.fetch_add(1, Ordering::Relaxed), from: from.into(), ..Cause::default() };
        let old = vm.globals.clone();
        let mut retained = self.retained.clone();
        let rng = vm.rng;
        let size = vm.size;
        let wake = vm.redraw_every;
        let keys = vm.keys.clone();
        let choosing = vm.choose_files;
        if !self.startup.allows(from == "open", from == "view") {
            return stop("Finish opening the window before starting another action.");
        }
        // An isolated check can spend many turns editing local state. Start
        // its transaction at the first source site that needs the host.
        vm.begin_pending = self.checking && !self.startup.pending() && vm.host.defer_empty_checks() && vm.host.isolated();
        if !vm.begin_pending {
            vm.cause.action = self.startup.begin(vm.host.as_mut(), vm.cause.action).or_else(stop)?;
        }
        // Initializers and conversions can call actions. They run before
        // the window accepts the revision, so they must not publish writes.
        vm.preparing = !persist;
        let mut weight = Weight::default();
        weight.bytes = vm.tables.bytes;
        let result = run(vm, &mut weight).and_then(|result| {
            if self.offered && (!vm.starts.is_empty() || vm.choose_files != choosing) {
                return stop("An offered action cannot start work after the caller leaves.");
            }
            let jobs = self.tasks.len() + vm.starts.len() + usize::from(vm.choose_files);
            if jobs > vm.limits.jobs {
                return too_much("Too many tasks are waiting.");
            }
            let p = vm.program.clone();
            for keep in &p.keeps {
                let i = keep.global as usize;
                if !old[i].is_same(&vm.globals[i])
                    && let Some(f) = keep.limit
                {
                    let limit = vm.call_func(&mut Machine::default(), f, [])?.as_int().max(0) as usize;
                    match &mut vm.globals[i] {
                        Value::List(_, list) if list.len() > limit => Arc::make_mut(list).truncate(limit),
                        Value::Map(_, entries) if entries.len() > limit => {
                            let excess = entries.len() - limit;
                            Arc::make_mut(entries).drain(..excess);
                        }
                        _ => {}
                    }
                }
            }
            for (i, before) in old.iter().enumerate() {
                if !vm.globals[i].is_same(before) {
                    // An unchanged root keeps its cost. A cursor move should not
                    // walk every paragraph in the document.
                    let start = vm.made;
                    vm.charge_value(&vm.globals[i].clone(), 0)?;
                    retained[i] = vm.made - start;
                }
                weight.bytes = weight.bytes.saturating_add(retained[i]);
            }
            for job in &self.tasks {
                job.machine.weigh(&mut weight);
            }
            for (_, args, _) in &vm.starts {
                for v in args {
                    weight.add(v);
                }
            }
            if weight.bytes > vm.limits.bytes {
                return too_much("The saved state exceeds the memory limit.");
            }
            if persist {
                for keep in &p.keeps {
                    let i = keep.global as usize;
                    if old[i].is_same(&vm.globals[i]) {
                        continue;
                    }
                    vm.may_write()?;
                    let g = &p.globals[i];
                    let mut stack = vm.origin.clone();
                    stack.push(g.at);
                    vm.source_stack(&stack)?;
                    let value = vm.encode(&vm.globals[i].clone(), &g.ty)?;
                    vm.host.keep(&g.name, &p.types.shape(&g.ty), value).or_else(stop)?;
                }
            }
            vm.interrupt()?;
            if !vm.begin_pending {
                self.startup.end_turn(vm.host.as_mut(), vm.cause.action).or_else(stop)?;
            }
            Ok(result)
        });
        vm.origin.clear();
        vm.preparing = false;
        let started = !std::mem::take(&mut vm.begin_pending);
        if result.is_err() {
            vm.tones.clear();
            if started {
                self.startup.rollback_turn(vm.host.as_mut());
            }
            vm.globals = old;
            vm.rng = rng;
            vm.keys = keys;
            vm.size = size;
            vm.redraw_every = wake;
            vm.starts.clear();
            vm.build = None;
            vm.choose_files = choosing;
        } else {
            vm.finish_tones(!self.offered && !self.checking && !self.startup.pending() && !matches!(from, "blur" | "close" | "view"));
            self.retained = retained;
            for (func, args, origin) in std::mem::take(&mut vm.starts) {
                let mut machine = Machine::default();
                vm.enter(&mut machine, func, args);
                self.tasks.push(Task { machine, at: vm.now, revision: self.revision, origin });
            }
        }
        result.map(|out| (out, weight))
    }

    /// Run the opening handler but hold its changes until commit_window.
    pub fn open_window(&mut self) -> Res<()> {
        if self.opened || self.vm.screen.revision != 0 {
            return stop("Open a fresh window before rendering it.");
        }
        self.startup.arm()?;
        self.open().inspect_err(|_| self.abort_window())
    }

    pub fn commit_window(&mut self) -> Res<()> {
        if self.startup.pending() && self.vm.screen.nodes.is_empty() {
            self.abort_window();
            return stop("The first window picture is incomplete.");
        }
        if self.startup.pending()
            && let Err(e) = self.vm.interrupt()
        {
            self.abort_window();
            return Err(e);
        }
        self.startup.commit(self.vm.host.as_mut()).inspect_err(|_| self.abort_window())
    }

    pub fn abort_window(&mut self) {
        if self.startup.pending() {
            self.startup.abort(self.vm.host.as_mut());
            self.cancel_tasks();
            self.callbacks.clear();
        }
    }

    pub fn open(&mut self) -> Res<()> {
        self.vm.tones.clear();
        if self.opened {
            return Ok(());
        }
        let timers = self.turn("open", |vm| {
            dispatch(vm, "open", None, &[])?;
            timers(vm)
        })?;
        self.opened = true;
        self.timers = timers;
        Ok(())
    }

    pub fn event(&mut self, event: &str, args: &[J]) -> Res<()> {
        if event == "open" {
            return self.open();
        }
        self.turn(event, |vm| dispatch(vm, event, None, args))
    }

    pub fn record_event(&mut self, event: &str, kind: &str, body: J) -> Res<()> {
        if !matches!(event, "changed" | "deleted") {
            return stop("Expected a record event.");
        }
        self.turn(event, |vm| dispatch(vm, event, Some(kind), &[body]))
    }

    pub fn render(&mut self, width: f64, height: f64) -> Res<View> {
        self.render_with(width, height, |_, view| Ok(view))
    }

    /// A process host encodes the frame before replacing the callbacks. If
    /// the packet is too large, controls on the last good frame still work.
    pub fn render_with<T>(&mut self, width: f64, height: f64, prepare: impl FnOnce(&Self, View) -> Res<T>) -> Res<T> {
        self.render_shared(width, height, |runtime, view| prepare(runtime, (*view).clone()))
    }

    /// Checks inspect the retained screen. The worker can encode that
    /// same tree without copying every control, property and callback.
    pub fn render_shared<T>(&mut self, width: f64, height: f64, prepare: impl FnOnce(&Self, Arc<View>) -> Res<T>) -> Res<T> {
        self.vm.tones.clear();
        self.vm.host.rendering(true);
        let outcome = self.build_frame(width, height, prepare);
        if outcome.is_ok() {
            self.vm.host.rendering(false);
        } else {
            self.vm.host.render_aborted();
            self.abort_window();
        }
        outcome
    }

    fn build_frame<T>(&mut self, width: f64, height: f64, prepare: impl FnOnce(&Self, Arc<View>) -> Res<T>) -> Res<T> {
        if !(0.0..=1_000_000.0).contains(&width) || !(0.0..=1_000_000.0).contains(&height) {
            return stop("Invalid window size.");
        }
        let revision = self.revision;
        let updated = self.updated;
        let ((view, callbacks, tables), _) = self.counting("view", true, |vm, weight| {
            vm.size = (width, height);
            if updated {
                vm.preparing = true;
                dispatch(vm, "updated", None, &[])?;
            }
            vm.build = Some(Builder::default());
            vm.parts.clear();
            vm.redraw_every = None;
            if let Some(f) = vm.program.view {
                vm.call_func(&mut Machine::default(), f, [])?;
            }
            for (i, g) in vm.program.globals.iter().enumerate() {
                if g.own
                    && let Value::Map(_, all) = &mut vm.globals[i]
                {
                    Arc::make_mut(all).retain(|k, _| vm.parts.contains(&(i as u16, k.0.as_int())));
                }
            }
            let mut builder = vm.build.take().expect("active view");
            let mut tables = std::mem::take(&mut builder.tables);
            let (view, callbacks) = builder.finish(revision)?;
            tables.capture(&view);
            weight.bytes = tables.bytes;
            Ok((view, callbacks, tables))
        })?;
        self.wake = self.vm.redraw_every.map(|duration| self.vm.now.saturating_add(duration));
        self.updated = false;
        if self.startup.pending() && view.nodes.is_empty() {
            return stop("This revision produced an empty window.");
        }
        let screen = Arc::new(view);
        // The worker encodes the proposed frame and its private window
        // state together, while the last accepted view remains callable.
        let previous = std::mem::replace(&mut self.vm.tables, tables);
        let result = match prepare(self, screen.clone()) {
            Ok(result) => result,
            Err(error) => {
                self.vm.tables = previous;
                return Err(error);
            }
        };
        self.callbacks = callbacks;
        self.vm.tables.publish(&previous, &mut self.vm.visible);
        self.vm.screen = screen;
        Ok(result)
    }

    pub fn invoke(&mut self, callback: u64, args: &[J]) -> Res<()> {
        self.vm.tones.clear();
        let Some(call) = self.callbacks.get(&callback).cloned() else { return stop("This control has changed. Read the current view and try again.") };
        if let Some(key) = call.table {
            return self.pick_table(&key, call.origin, call.function, args);
        }
        self.turn("control", |vm| {
            vm.origin = call.origin;
            let Value::Fn(f) = &call.function else { return stop("The control has no action.") };
            let args = arguments(vm, f.func, args, false)?;
            vm.call(&mut Machine::default(), &call.function, args)?;
            Ok(())
        })
    }

    /// For a trusted debugger. A remote caller can use only named offers.
    pub fn call(&mut self, name: &str, args: &[J]) -> Res<J> {
        self.vm.tones.clear();
        let Some(i) =
            self.vm.program.funcs.iter().position(|f| &*f.name == name && f.captured.is_empty() && matches!(f.sort, Some(Sort::Action | Sort::Fn)) && (f.at.start as usize) <= self.vm.program.ends)
        else {
            return stop("No callable function has that name.");
        };
        self.run_named(i as u32, name, args)
    }
    pub fn offer(&mut self, name: &str, args: &[J]) -> Res<J> {
        self.vm.tones.clear();
        let Some(offer) = self.vm.program.offers.iter().find(|o| &*o.name == name) else { return stop("This app does not export that offer.") };
        self.run_named(offer.func, name, args)
    }
    pub fn offer_from(&mut self, caller: &str, name: &str, args: &[J]) -> Res<J> {
        self.vm.host.caller(Some(caller));
        self.offered = true;
        let outcome = self.offer(name, args);
        self.offered = false;
        self.vm.host.caller(None);
        outcome
    }
    fn run_named(&mut self, id: u32, name: &str, args: &[J]) -> Res<J> {
        self.turn(name, |vm| {
            let args = arguments(vm, id, args, false)?;
            let result = vm.call_func(&mut Machine::default(), id, args)?;
            let ty = vm.program.funcs[id as usize].result.clone().unwrap_or(Type::Nothing);
            vm.encode(&result, &ty)
        })
    }

    /// Private globals for a trusted caller. This can contain drafts.
    /// Use the visible controls when answering an inspection request.
    pub fn state(&self) -> J {
        let vm = &self.vm;
        J::Object(vm.program.globals.iter().zip(&vm.globals).filter(|(g, _)| g.kind != GlobalKind::Let).map(|(g, v)| (g.name.to_string(), vm.to_json(v, &g.ty))).collect())
    }

    /// Include ownership and structural type information with a native window's
    /// private snapshot. A new declaration cannot inherit an unrelated value
    /// by reusing its name.
    pub fn window_state(&self) -> J {
        let mut state = self.state();
        let slots = self.vm.program.globals.iter().filter(|g| g.kind != GlobalKind::Let).map(|g| (g.name.to_string(), slot(&self.vm, g))).collect::<serde_json::Map<_, _>>();
        state["$otalk"] = json!({"version":crate::WINDOW_FORMAT,"app":self.vm.program.name,"slots":slots,"removed":self.removed});
        self.vm.tables.stamp(&mut state["$otalk"]);
        self.vm.layers.reads.stamp(self.vm.host.as_ref(), state["$otalk"].as_object_mut().expect("window metadata"));
        state
    }

    pub fn restore(&mut self, state: &J) -> Res<()> {
        self.restore_values(state, true)
    }

    /// Seed a fresh window with former keeps selected by the trusted
    /// upgrade path. The open handler still runs when the window opens.
    pub fn import_window(&mut self, state: &J) -> Res<()> {
        if self.opened || self.imported || self.updated || self.vm.screen.revision != 0 || !self.tasks.is_empty() {
            return stop("Import the saved values before opening the window.");
        }
        self.transact("import", false, |vm| {
            let p = vm.program.clone();
            vm.charge_json(state)?;
            let Some(fields) = state.as_object() else { return stop("Missing saved window values.") };
            let meta = &state["$otalk"];
            let Some(slots) = meta["slots"].as_object() else { return stop("Missing saved window types.") };
            if meta["version"] != crate::WINDOW_FORMAT || meta["app"].as_str() != Some(p.name.as_ref()) || slots.len() + 1 != fields.len() {
                return stop("These saved values belong to a different app or state version.");
            }
            let mut matched = 0;
            for (i, g) in p.globals.iter().enumerate() {
                let Some(value) = fields.get(g.name.as_ref()) else { continue };
                let mut before = slot(vm, g);
                before["storage"] = json!("keep");
                if g.kind != GlobalKind::State || g.own || !before["owner"].is_null() || slots.get(g.name.as_ref()) != Some(&before) {
                    return stop(format!("The saved value of {} does not match this window.", g.name));
                }
                assign(vm, i, value)?;
                matched += 1;
            }
            if matched != slots.len() {
                return stop("This window has no matching field for a saved value.");
            }
            Ok(())
        })?;
        self.imported = true;
        Ok(())
    }

    /// Use the target revision's settings and the data owner's current
    /// keeps. A window snapshot can supply a keep the owner doesn't have.
    /// The next render dispatches updated before building the view.
    pub fn restore_window(&mut self, state: &J) -> Res<()> {
        self.restore_values(state, false)
    }
    fn restore_values(&mut self, state: &J, settings: bool) -> Res<()> {
        let Some(fields) = state.as_object() else { return stop("Saved window state must be an object.") };
        let schema = fields.get("$otalk");
        if let Some(meta) = schema
            && (meta["version"] != crate::WINDOW_FORMAT || meta["app"].as_str() != Some(self.vm.program.name.as_ref()) || !meta["slots"].is_object())
        {
            return stop("This window snapshot belongs to a different app or state version.");
        }
        self.vm.layers.reads.authorize(self.vm.host.as_mut(), state)?;
        let ((timers, removed, tables), _) = self.counting("restore", false, |vm, weight| {
            let p = vm.program.clone();
            let mut saved = BTreeMap::<String, (J, J)>::new();
            if let Some(meta) = schema {
                if let Some(removed) = meta.get("removed") {
                    vm.charge_json(removed)?;
                    saved = match serde_json::from_value(removed.clone()) {
                        Ok(values) => values,
                        Err(_) => return stop("This snapshot has invalid saved declarations."),
                    };
                }
                for (key, v) in fields {
                    if key == "$otalk" {
                        continue;
                    }
                    let info = &meta["slots"][key];
                    if info.is_null() {
                        return stop("A saved declaration has no type information.");
                    }
                    if !settings && info["storage"] == "setting" {
                        continue;
                    }
                    vm.charge_json(v)?;
                    saved.insert(key.clone(), (info.clone(), v.clone()));
                }
            }
            for (i, g) in p.globals.iter().enumerate() {
                if g.kind == GlobalKind::Let || (!settings && g.kind == GlobalKind::Setting) {
                    continue;
                }
                let from_owner = !settings && vm.loaded_keeps.contains(&i);
                if let Some((info, value)) = saved.remove(g.name.as_ref()) {
                    let expected = slot(vm, g);
                    let same_owner = info.get("owner") == expected.get("owner");
                    // Moving a keep into a window and undoing that change
                    // both require the same declaration and structural type.
                    let moved = !settings
                        && same_owner
                        && info["shape"] == expected["shape"]
                        && matches!((info["storage"].as_str(), g.kind), (Some("keep"), GlobalKind::State) | (Some("state"), GlobalKind::Keep));
                    if info == expected || moved {
                        if moved && from_owner && vm.decode_saved(&value, &g.ty, 0)? != vm.globals[i] {
                            return stop(format!("The saved value of {} differs from this window. Keep the window open and save a copy of your edits.", g.name));
                        } else if !from_owner {
                            assign(vm, i, &value)?;
                        }
                    } else if same_owner
                        && info["storage"] == expected["storage"]
                        && let Some((from, f)) = conversion(&p, i)
                        && info["shape"] == p.types.shape(from)
                    {
                        if !from_owner {
                            vm.globals[i] = convert(vm, &value, from, f, &g.name)?;
                        }
                    } else {
                        return stop(format!("The owner or type of {} changed. Convert the saved value first.", g.name));
                    }
                } else if schema.is_none()
                    && !from_owner
                    && vm.layers.owner(g.at).is_none()
                    && let Some(value) = fields.get(g.name.as_ref())
                {
                    assign(vm, i, value)?;
                }
            }
            let tables = Tables::restore(schema);
            weight.bytes = tables.bytes;
            Ok((timers(vm)?, saved, tables))
        })?;
        self.removed = removed;
        self.vm.tables = tables;
        self.timers = timers;
        self.opened = true;
        self.tasks.clear();
        self.callbacks.clear();
        self.updated = true;
        Ok(())
    }

    /// Transfer mutable globals by their declared name and structural type.
    /// Removed values stay available if that revision is restored.
    pub fn transfer(&mut self, old: &Runtime) -> Res<()> {
        self.transfer_values(old, true)
    }
    /// Stage a window with current input and the candidate's settings.
    /// Call advance only after all participating windows commit.
    pub fn transfer_window(&mut self, old: &Runtime) -> Res<()> {
        self.transfer_values(old, false)
    }
    fn transfer_values(&mut self, old: &Runtime, settings: bool) -> Res<()> {
        if self.vm.program.name != old.vm.program.name {
            return stop("These revisions belong to different apps.");
        }
        let now = self.vm.now;
        self.set_clock(old.vm.now);
        if let Err(e) = self.restore_values(&old.window_state(), settings) {
            self.set_clock(now);
            return Err(e);
        }
        self.vm.rng = old.vm.rng;
        self.vm.size = old.vm.size;
        self.vm.dark = old.vm.dark;
        self.vm.colors = old.vm.colors.clone();
        self.vm.visible = old.vm.visible.clone();
        self.opened = old.opened;
        Ok(())
    }

    /// Publish the candidate only after the new view has rendered successfully.
    pub fn replace(&mut self, program: Arc<Program>) -> Res<View> {
        if self.startup.pending() {
            return stop("Finish opening this window before applying the update.");
        }
        validate(&program, self.vm.host.as_ref())?;
        let mut candidate = Self::new_without_init(program);
        candidate.vm.limits = self.vm.limits;
        candidate.vm.cancel = self.vm.cancel.clone();
        candidate.vm.deadline = self.vm.deadline;
        candidate.zone = self.zone.clone();
        candidate.vm.now = self.vm.now;
        std::mem::swap(&mut self.vm.host, &mut candidate.vm.host);
        let result = (|| {
            candidate.transact("initial values", false, |vm| init(vm, false))?;
            candidate.transfer(self)?;
            let (w, h) = self.vm.size;
            candidate.render(w, h)
        })();
        match result {
            Ok(view) => {
                candidate.files = self.files.take();
                *self = candidate;
                Ok(view)
            }
            Err(err) => {
                std::mem::swap(&mut self.vm.host, &mut candidate.vm.host);
                Err(err)
            }
        }
    }

    fn new_without_init(program: Arc<Program>) -> Self {
        Self {
            retained: vec![0; program.globals.len()],
            vm: Vm::new(program, Box::new(Isolated)),
            revision: revision(),
            opened: false,
            zone: TimeZone::UTC,
            files: None,
            tasks: vec![],
            timers: vec![],
            wake: None,
            callbacks: HashMap::new(),
            startup: crate::WindowStart::default(),
            imported: false,
            updated: false,
            removed: BTreeMap::new(),
            offered: false,
            checking: false,
            focus: None,
            sandbox: Default::default(),
        }
    }

    pub fn setting(&mut self, name: &str, value: J) -> Res<()> {
        let Some(i) = self.vm.program.global(name) else { return stop("There is no setting with that name.") };
        if self.vm.program.globals[i as usize].kind != GlobalKind::Setting {
            return stop("That name does not refer to a setting.");
        }
        let timers = self.turn("setting", |vm| {
            assign(vm, i as usize, &value)?;
            timers(vm)
        })?;
        if self.opened {
            self.timers = timers;
        }
        Ok(())
    }

    pub fn settings(&mut self) -> Res<J> {
        self.turn("settings", |vm| {
            let p = vm.program.clone();
            let mut all = serde_json::Map::new();
            for s in &p.settings {
                let g = &p.globals[s.global as usize];
                let v = vm.globals[s.global as usize].clone();
                let choices = match &s.choices {
                    Choices::Ints(lo, hi) | Choices::Durations(lo, hi) => json!({"min":lo,"max":hi}),
                    Choices::Nums(lo, hi) => json!({"min":lo,"max":hi}),
                    Choices::List(f) => {
                        let list = vm.call_func(&mut Machine::default(), *f, [])?;
                        vm.encode(&list, &Type::list(g.ty.clone()))?
                    }
                    Choices::Any => match &g.ty {
                        Type::Bool => json!([true, false]),
                        Type::Enum(e) => p.types.enums[*e as usize].cases.iter().filter(|(_, fields)| fields.is_empty()).map(|(n, _)| J::from(n.to_string())).collect(),
                        _ => J::Null,
                    },
                };
                let mut label = |f: Option<u32>| -> Res<Option<String>> { f.map(|f| vm.call_func(&mut Machine::default(), f, [v.clone()]).map(|r| r.as_str().to_owned())).transpose() };
                let (reads, effect) = (label(s.reads)?, label(s.effect)?);
                all.insert(g.name.to_string(), json!({"type":p.types.show(&g.ty),"value":vm.encode(&v,&g.ty)?,"choices":choices,"step":s.step,"reads":reads,"effect":effect}));
            }
            Ok(J::Object(all))
        })
    }
}

pub(crate) fn init(vm: &mut Vm, restart: bool) -> Res<()> {
    let p = vm.program.clone();
    if !restart {
        vm.layers = crate::layers::Layers::new(vm.host.origins(), &p)?;
    }
    for index in &p.order {
        let i = *index as usize;
        let g = &p.globals[i];
        if restart && matches!(g.kind, GlobalKind::Keep | GlobalKind::Setting) {
            continue;
        }
        if g.kind == GlobalKind::Keep {
            vm.source_stack(&[g.at])?;
            let saved = match vm.host.kept(&g.name, &p.types.shape(&g.ty)) {
                Ok(value) => value,
                Err(issue) => {
                    let Some((from, f)) = conversion(&p, i) else { return stop(issue) };
                    vm.source_stack(&[g.at])?;
                    let Some(prior) = vm.host.kept(&g.name, &p.types.shape(from)).or_else(stop)? else { return stop(issue) };
                    vm.globals[i] = convert(vm, &prior, from, f, &g.name)?;
                    vm.loaded_keeps.insert(i);
                    continue;
                }
            };
            if let Some(stored) = saved {
                let src = vm.sources.named(&format!("keep {}", g.name));
                vm.globals[i] = vm.decode_saved(&stored, &g.ty, src).map_err(|mut e| {
                    e.at = g.at;
                    e.say = format!("Cannot load {}. {}", g.name, e.say);
                    e
                })?;
                vm.loaded_keeps.insert(i);
                continue;
            }
        }
        vm.globals[i] = match g.init {
            Some(f) => vm.call_func(&mut Machine::default(), f, [])?,
            None => empty(&p, &g.ty),
        };
    }
    Ok(())
}

fn conversion(p: &Program, index: usize) -> Option<(&Type, u32)> {
    let (from, f) = p.keeps.iter().find(|k| k.global as usize == index)?.convert.as_ref()?;
    Some((from, *f))
}

fn convert(vm: &mut Vm, value: &J, from: &Type, f: u32, name: &str) -> Res {
    let src = vm.sources.named(&format!("keep {name}"));
    let old = vm.decode_saved(value, from, src)?;
    vm.call_func(&mut Machine::default(), f, [old])
}

fn slot(vm: &Vm, g: &otalk_lang::check::Global) -> J {
    json!({"owner":vm.layers.owner(g.at),"shape":vm.program.types.shape(&g.ty),"storage":match g.kind {
        GlobalKind::State=>"state", GlobalKind::Keep=>"keep",GlobalKind::Setting=>"setting",GlobalKind::Let=>"let"
    }})
}

fn assign(vm: &mut Vm, i: usize, value: &J) -> Res<()> {
    let p = vm.program.clone();
    let g = &p.globals[i];
    let candidate = vm.decode_saved(value, &g.ty, 0)?;
    if let Some(s) = p.settings.iter().find(|s| s.global as usize == i)
        && !legal(vm, s, &candidate)?
    {
        return stop(format!("Choose a permitted value for {}.", g.name));
    }
    vm.globals[i] = candidate;
    Ok(())
}
fn legal(vm: &mut Vm, s: &Setting, v: &Value) -> Res<bool> {
    let fits = |n: f64, start: f64| {
        s.step.is_none_or(|step| {
            let offset = (n - start) / step;
            (offset - offset.round()).abs() < 1e-7
        })
    };
    Ok(match &s.choices {
        Choices::Ints(a, b) | Choices::Durations(a, b) => (*a..=*b).contains(&v.as_int()) && fits(v.as_num(), *a as f64),
        Choices::Nums(a, b) => (*a..=*b).contains(&v.as_num()) && fits(v.as_num(), *a),
        Choices::List(f) => vm.call_func(&mut Machine::default(), *f, [])?.as_list().contains(v),
        Choices::Any => true,
    })
}

fn arguments(vm: &mut Vm, f: u32, args: &[J], files: bool) -> Res<Vec<Value>> {
    let p = vm.program.clone();
    let code = &p.funcs[f as usize];
    if code.inputs.len() != args.len() || code.params as usize != args.len() {
        return stop(format!("Expected {} arguments for {}.", code.params, code.name));
    }
    let src = vm.sources.named(TYPED);
    args.iter()
        .zip(&code.inputs)
        .map(|(j, t)| {
            let handle = |j: &J| match j.as_str().filter(|s| !s.is_empty() && s.len() <= 4096) {
                Some(s) => Ok(Value::File(src, Arc::new(s.to_string()))),
                None => stop("Invalid file handle."),
            };
            match t {
                Type::File if files => handle(j),
                Type::List(inner) if files && **inner == Type::File => {
                    let Some(inputs) = j.as_array() else { return stop("Expected file handles.") };
                    vm.items(inputs.len())?;
                    inputs.iter().map(handle).collect::<Res<Vec<_>>>().map(Value::list)
                }
                _ => vm.decode(j, t, src),
            }
        })
        .collect()
}

fn dispatch(vm: &mut Vm, event: &str, kind: Option<&str>, args: &[J]) -> Res<()> {
    let p = vm.program.clone();
    if matches!(event, "key" | "key_up")
        && let Some(key) = args.first().and_then(|j| j["name"].as_str())
    {
        if event == "key" {
            vm.keys.insert(key.to_owned());
        } else {
            vm.keys.remove(key);
        }
    }
    for on in &p.ons {
        if &*on.event != event || on.kind.map(|i| p.types.records[i as usize].name.as_ref()) != kind {
            continue;
        }
        let args = arguments(vm, on.body, args, matches!(event, "drop" | "open_file"))?;
        if let Some(f) = on.when
            && !vm.call_func(&mut Machine::default(), f, args.clone())?.as_bool()
        {
            continue;
        }
        vm.call_func(&mut Machine::default(), on.body, args)?;
    }
    Ok(())
}
fn timers(vm: &mut Vm) -> Res<Vec<Timer>> {
    let p = vm.program.clone();
    let mut result = Vec::new();
    for (index, on) in p.ons.iter().enumerate() {
        if let Some(f) = on.every {
            let every = vm.call_func(&mut Machine::default(), f, [])?.as_int().max(16);
            if let Some(at) = vm.now.checked_add(every) {
                result.push(Timer { index, every, at });
            }
        }
    }
    Ok(result)
}
