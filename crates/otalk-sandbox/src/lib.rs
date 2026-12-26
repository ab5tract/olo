//! Run an otalk app in a restricted child with typed requests for host services.
//! Native windows always launch a child. An explicitly enabled command host
//! also uses children for regression checks and previews.
//!
//! Dispatch the single argument `sandbox-init` to [`worker`] before opening a
//! profile or starting threads. Call [`enable`] in the normal host to isolate
//! checks. Use [`Runtime::launch`] for each window. The host supplies the
//! compiled program, imported interfaces and the adapter that owns the grants.
//! The child recompiles the source after installing its system call filter.
//!
//! On the private socket, each end sends a 16-byte greeting before the host
//! sends source. It contains OTWK followed by three big-endian u32 values,
//! the minimum and maximum supported versions and a capability mask. Bits
//! zero through two require scoped calls, window state and isolated checks.
//! Both endpoints must support [`VERSION`] and all three features.
//! Each subsequent message has
//! a big-endian u32 version and u32 length, then up to 16 MiB of UTF-8 JSON.
//! A command may request host operations before returning its single answer.
//! If the child exits, the parent rolls back open writes. The parent never
//! retries an action after a missing reply.

mod broker;
mod child;
mod process;
mod restrict;
mod wire;

use std::{
    collections::BTreeMap,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use otalk_lang::{Interface, Program};
use otalk_runtime::{Files, Host, Limits, Runtime as Local, Stop, View};
use process::Process;
use serde_json::Value as J;
use wire::{Operation, Output};

pub use child::worker;
pub use wire::VERSION;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Call once in an executable that handles sandbox-init before normal startup.
pub fn enable() {
    ENABLED.store(true, Ordering::Release)
}

type Res<T> = Result<T, Stop>;

fn error(text: impl Into<String>) -> Stop {
    Stop { say: text.into(), at: Default::default(), func: "".into(), expected: false, limit: false }
}

fn encoding_error(cause: anyhow::Error) -> Stop {
    if cause.is::<wire::TooLarge>() { Stop { limit: true, ..error(wire::TooLarge.to_string()) } } else { error("The app could not encode a worker message.") }
}

enum Engine {
    Local(Box<Local>),
    Child(Box<Process>),
}

pub struct Runtime(Engine);
impl From<Local> for Runtime {
    fn from(vm: Local) -> Self {
        Self::local(vm)
    }
}

impl Runtime {
    pub fn local(vm: Local) -> Self {
        Self(Engine::Local(Box::new(vm)))
    }

    pub fn launch(program: Arc<Program>, imports: Vec<Interface>, host: Box<dyn Host>, clock: i64, seed: u64, zone: &str) -> Res<Self> {
        Self::launch_with_cancel(program, imports, host, clock, seed, zone, Arc::default())
    }

    /// Install the window's cancellation flag before the worker requests
    /// host services for any state initializers.
    pub fn launch_with_cancel(program: Arc<Program>, imports: Vec<Interface>, host: Box<dyn Host>, clock: i64, seed: u64, zone: &str, cancel: Arc<AtomicBool>) -> Res<Self> {
        Ok(Self(Engine::Child(Box::new(Process::launch(program, imports, host, clock, seed, zone, cancel)?))))
    }

    /// Libraries embedded in tests have no worker entry point. The command
    /// host opts into process isolation before constructing any check runner.
    pub fn configured(program: Arc<Program>, imports: Vec<Interface>, host: Box<dyn Host>, clock: i64, seed: u64, zone: &str) -> Res<Self> {
        if ENABLED.load(Ordering::Acquire) { Self::launch(program, imports, host, clock, seed, zone) } else { Local::configured(program, host, clock, seed, zone).map(Self::local) }
    }

    pub fn program(&self) -> &Arc<Program> {
        match &self.0 {
            Engine::Local(vm) => vm.program(),
            Engine::Child(p) => &p.broker.program,
        }
    }
    pub fn set_cancel(&mut self, cancel: Arc<AtomicBool>) {
        match &mut self.0 {
            Engine::Local(vm) => vm.set_cancel(cancel),
            Engine::Child(p) => {
                p.broker.host.set_cancel(cancel.clone());
                p.cancel = cancel;
            }
        }
    }
    pub fn on_refresh(&mut self, notify: Arc<dyn Fn() + Send + Sync>) {
        match &mut self.0 {
            Engine::Local(vm) => vm.on_refresh(notify),
            Engine::Child(p) => p.broker.host.on_refresh(notify),
        }
    }
    pub fn set_limits(&mut self, limits: Limits) {
        match &mut self.0 {
            Engine::Local(vm) => vm.set_limits(limits),
            Engine::Child(p) => p.options.limits = Some(limits),
        }
    }
    pub fn set_clock(&mut self, clock: i64) {
        match &mut self.0 {
            Engine::Local(vm) => vm.set_clock(clock),
            Engine::Child(p) => p.options.clock = Some(clock),
        }
    }
    pub fn set_deadline(&mut self, end: Instant) {
        match &mut self.0 {
            Engine::Local(vm) => vm.set_deadline(end),
            Engine::Child(p) => p.deadline = Some(end),
        }
    }
    pub fn set_files(&mut self, files: Box<dyn Files>) {
        match &mut self.0 {
            Engine::Local(vm) => vm.set_files(files),
            Engine::Child(p) => p.broker.files = Some(files),
        }
    }
    pub fn set_theme(&mut self, dark: bool, colors: BTreeMap<String, u32>) {
        match &mut self.0 {
            Engine::Local(vm) => vm.set_theme(dark, colors),
            Engine::Child(p) => p.options.theme = Some((dark, colors)),
        }
    }
    pub fn set_visible(&mut self, key: &str, rows: Range<usize>, cols: Range<usize>) {
        match &mut self.0 {
            Engine::Local(vm) => vm.set_visible(key, rows, cols),
            Engine::Child(p) => {
                p.visible.insert(key.to_owned(), (rows.clone(), cols.clone()));
                p.options.visible.push((key.to_owned(), rows, cols));
            }
        }
    }
    pub fn next_wake(&self) -> Option<i64> {
        match &self.0 {
            Engine::Local(vm) => vm.next_wake(),
            Engine::Child(p) => p.wake,
        }
    }
    pub fn take_trace(&mut self) -> Vec<String> {
        match &mut self.0 {
            Engine::Local(vm) => vm.take_trace(),
            Engine::Child(p) => std::mem::take(&mut p.trace),
        }
    }
    pub fn open(&mut self) -> Res<()> {
        match &mut self.0 {
            Engine::Local(vm) => vm.open(),
            Engine::Child(p) => done(p, Operation::Open),
        }
    }
    pub fn event(&mut self, name: &str, args: &[J]) -> Res<()> {
        match &mut self.0 {
            Engine::Local(vm) => vm.event(name, args),
            Engine::Child(p) => done(p, Operation::Event(name.into(), args.to_vec())),
        }
    }
    pub fn invoke(&mut self, id: u64, args: &[J]) -> Res<()> {
        match &mut self.0 {
            Engine::Local(vm) => vm.invoke(id, args),
            Engine::Child(p) => {
                let id = p.callback(id)?;
                done(p, Operation::Invoke(id, args.to_vec()))
            }
        }
    }
    pub fn advance(&mut self, millis: i64) -> Res<()> {
        match &mut self.0 {
            Engine::Local(vm) => vm.advance(millis),
            Engine::Child(p) => done(p, Operation::Advance(millis)),
        }
    }
    pub fn key(&mut self, key: &str, down: bool) -> Res<()> {
        match &mut self.0 {
            Engine::Local(vm) => vm.key(key, down),
            Engine::Child(p) => done(p, Operation::Key(key.into(), down)),
        }
    }
    pub fn setting(&mut self, name: &str, value: J) -> Res<()> {
        match &mut self.0 {
            Engine::Local(vm) => vm.setting(name, value),
            Engine::Child(p) => done(p, Operation::Setting(name.into(), value)),
        }
    }
    pub fn settings(&mut self) -> Res<J> {
        match &mut self.0 {
            Engine::Local(vm) => vm.settings(),
            Engine::Child(p) => value(p, Operation::Settings),
        }
    }
    pub fn run_check(&mut self, index: usize) -> Res<()> {
        match &mut self.0 {
            Engine::Local(vm) => vm.run_check(index),
            Engine::Child(p) => done(p, Operation::Check(index)),
        }
    }
    pub fn offer_from(&mut self, caller: &str, name: &str, args: &[J]) -> Res<J> {
        match &mut self.0 {
            Engine::Local(vm) => vm.offer_from(caller, name, args),
            Engine::Child(p) => {
                p.broker.host.caller(Some(caller));
                let out = value(p, Operation::Offer(name.into(), args.to_vec()));
                p.broker.host.caller(None);
                out
            }
        }
    }
    pub fn render(&mut self, w: f64, h: f64) -> Res<View> {
        match &mut self.0 {
            Engine::Local(vm) => vm.render(w, h),
            Engine::Child(p) => {
                p.broker.host.rendering(true);
                let result = p.command(Operation::Render(w, h)).and_then(|frame| match frame {
                    Output::Rendered { view, state } if state.is_object() => p.publish(view, state),
                    _ => Err(error("Expected a window description.")),
                });
                if result.is_ok() {
                    p.broker.host.rendering(false);
                } else {
                    p.broker.host.render_aborted();
                }
                result
            }
        }
    }

    /// The state paired with the most recent successful render.
    pub fn state(&self) -> J {
        match &self.0 {
            Engine::Local(vm) => vm.window_state(),
            Engine::Child(p) => p.state.clone(),
        }
    }
    pub fn restore_window(&mut self, state: &J) -> Res<()> {
        match &mut self.0 {
            Engine::Local(vm) => vm.restore_window(state),
            Engine::Child(p) => done(p, Operation::Restore(state.clone(), true)),
        }
    }
    pub fn transfer_window(&mut self, old: &Self) -> Res<()> {
        if let (Engine::Local(vm), Engine::Local(before)) = (&mut self.0, &old.0) {
            return vm.transfer_window(before);
        }
        let (p, before) = (self.program(), old.program());
        if p.name != before.name {
            return Err(error("These revisions belong to different apps."));
        }
        let (clock, visible) = match &old.0 {
            Engine::Local(vm) => (vm.clock(), vm.visible_ranges()),
            Engine::Child(process) => (process.clock, &process.visible),
        };
        self.set_clock(clock);
        self.restore_window(&old.state())?;
        // The kit only sends changed ranges. The first render of a new
        // worker must therefore start at the previous scroll position.
        for (key, (rows, cols)) in visible {
            self.set_visible(key, rows.clone(), cols.clone());
        }
        Ok(())
    }

    /// True after the worker has stopped or the host has detected a lost
    /// connection. Retrying requires a fresh worker and the last snapshot.
    pub fn stopped(&self) -> bool {
        matches!(&self.0, Engine::Child(worker) if worker.stopped())
    }

    pub fn stop(&mut self) {
        match &mut self.0 {
            Engine::Local(vm) => vm.cancel_tasks(),
            Engine::Child(p) => p.stop(),
        }
    }
}

fn done(p: &mut Process, op: Operation) -> Res<()> {
    match p.command(op)? {
        Output::Done => Ok(()),
        _ => Err(error("Expected an acknowledgement from the worker.")),
    }
}
fn value(p: &mut Process, op: Operation) -> Res<J> {
    match p.command(op)? {
        Output::Json(value) => Ok(value),
        _ => Err(error("Expected a value from the worker.")),
    }
}
