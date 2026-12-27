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
//! Both endpoints must support [`VERSION`] and all three features. Bit
//! three lets an isolated process start a fresh VM after a passing check.
//! Bit four supports importing former keeps into a new window before open.
//! Bit five lets the host request elapsed times for task slices.
//! When both ends set bit six the parent sends window source, waits
//! for Compiled and then sends the initialization values. Otherwise
//! the first packet remains the original Start, including for checks.
//! Bit seven lets an isolated check host delay opening a transaction
//! until the first operation that calls the host. A worker using this
//! option cannot reset into a host that requires every transaction.
//! Bits eight and nine cover desktop tasks and their completion times.
//! Bit ten allows a live worker to include sound cues in an action's
//! answer. Checks and older peers receive the original answer format.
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
use otalk_runtime::{Files, Host, Limits, Runtime as Local, Stop, TaskTimings, Tone, View};
use process::Process;
use serde_json::Value as J;
use wire::{Operation, Output};

pub use child::worker;
pub use process::PendingWindow;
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

pub struct Runtime {
    engine: Engine,
    passed: bool,
    sound_turn: bool,
}

/// Supply these only after the data owner accepts the window's revision.
pub struct WindowBinding {
    pub host: Box<dyn Host>,
    pub clock: i64,
    pub seed: u64,
    pub zone: String,
}
impl From<Local> for Runtime {
    fn from(vm: Local) -> Self {
        Self::local(vm)
    }
}

impl Runtime {
    fn new(engine: Engine) -> Self {
        Self { engine, passed: false, sound_turn: false }
    }

    fn command(&mut self) -> &mut Engine {
        self.passed = false;
        self.sound_turn = false;
        match &mut self.engine {
            Engine::Local(vm) => drop(vm.take_tones()),
            Engine::Child(p) => p.tones.clear(),
        }
        &mut self.engine
    }

    fn turn<T>(&mut self, run: impl FnOnce(&mut Engine) -> Res<T>) -> Res<T> {
        let output = run(self.command())?;
        self.sound_turn = true;
        Ok(output)
    }

    pub fn local(vm: Local) -> Self {
        Self::new(Engine::Local(Box::new(vm)))
    }

    pub fn launch(program: Arc<Program>, imports: Vec<Interface>, host: Box<dyn Host>, clock: i64, seed: u64, zone: &str) -> Res<Self> {
        Self::launch_with_cancel(program, imports, host, clock, seed, zone, Arc::default())
    }

    /// Install the window's cancellation flag before the worker requests
    /// host services for any state initializers.
    pub fn launch_with_cancel(program: Arc<Program>, imports: Vec<Interface>, host: Box<dyn Host>, clock: i64, seed: u64, zone: &str, cancel: Arc<AtomicBool>) -> Res<Self> {
        Ok(Self::new(Engine::Child(Box::new(Process::launch(program, imports, host, clock, seed, zone, cancel)?))))
    }

    /// Run on a window worker. The restricted compiler starts while
    /// `bind` verifies the data connection and the direct imports. Only
    /// a successful binding lets the worker initialize the app.
    pub fn launch_window(program: Arc<Program>, imports: Vec<Interface>, cancel: Arc<AtomicBool>, bind: impl FnOnce(&[Interface]) -> anyhow::Result<WindowBinding>) -> anyhow::Result<Self> {
        Ok(Self::new(Engine::Child(Box::new(Process::window(None, program, imports, cancel, bind)?))))
    }

    /// Consume a fresh child after publication. The same checks as
    /// [`Self::launch_window`] precede compilation and initialization.
    pub fn launch_prepared_window(
        pending: PendingWindow,
        program: Arc<Program>,
        imports: Vec<Interface>,
        cancel: Arc<AtomicBool>,
        bind: impl FnOnce(&[Interface]) -> anyhow::Result<WindowBinding>,
    ) -> anyhow::Result<Self> {
        Ok(Self::new(Engine::Child(Box::new(Process::window(Some(pending), program, imports, cancel, bind)?))))
    }

    /// Libraries embedded in tests have no worker entry point. The command
    /// host opts into process isolation before constructing any check runner.
    pub fn configured(program: Arc<Program>, imports: Vec<Interface>, host: Box<dyn Host>, clock: i64, seed: u64, zone: &str) -> Res<Self> {
        Self::configured_with_cancel(program, imports, host, clock, seed, zone, Arc::default())
    }

    pub fn configured_with_cancel(program: Arc<Program>, imports: Vec<Interface>, host: Box<dyn Host>, clock: i64, seed: u64, zone: &str, cancel: Arc<AtomicBool>) -> Res<Self> {
        if ENABLED.load(Ordering::Acquire) {
            Self::launch_with_cancel(program, imports, host, clock, seed, zone, cancel)
        } else {
            Local::configured_with_cancel(program, host, clock, seed, zone, cancel).map(Self::local)
        }
    }

    pub fn program(&self) -> &Arc<Program> {
        match &self.engine {
            Engine::Local(vm) => vm.program(),
            Engine::Child(p) => &p.broker.program,
        }
    }
    pub fn set_cancel(&mut self, cancel: Arc<AtomicBool>) {
        match self.command() {
            Engine::Local(vm) => vm.set_cancel(cancel),
            Engine::Child(p) => {
                p.broker.host.set_cancel(cancel.clone());
                p.cancel = cancel;
            }
        }
    }
    pub fn on_refresh(&mut self, notify: Arc<dyn Fn() + Send + Sync>) {
        match self.command() {
            Engine::Local(vm) => vm.on_refresh(notify),
            Engine::Child(p) => p.broker.host.on_refresh(notify),
        }
    }
    pub fn set_limits(&mut self, limits: Limits) {
        match self.command() {
            Engine::Local(vm) => vm.set_limits(limits),
            Engine::Child(p) => p.options.limits = Some(limits),
        }
    }
    pub fn set_clock(&mut self, clock: i64) {
        match self.command() {
            Engine::Local(vm) => vm.set_clock(clock),
            Engine::Child(p) => p.options.clock = Some(clock),
        }
    }
    /// A live desktop request can finish later than the requested wake.
    pub fn clock(&self) -> i64 {
        match &self.engine {
            Engine::Local(vm) => vm.clock(),
            Engine::Child(p) => p.options.clock.unwrap_or(p.clock),
        }
    }
    pub fn set_deadline(&mut self, end: Instant) {
        match self.command() {
            Engine::Local(vm) => vm.set_deadline(end),
            Engine::Child(p) => p.deadline = Some(end),
        }
    }
    pub fn set_files(&mut self, files: Box<dyn Files>) {
        match self.command() {
            Engine::Local(vm) => vm.set_files(files),
            Engine::Child(p) => p.broker.files = Some(files),
        }
    }
    pub fn set_theme(&mut self, dark: bool, colors: BTreeMap<String, u32>) {
        match self.command() {
            Engine::Local(vm) => vm.set_theme(dark, colors),
            Engine::Child(p) => p.options.theme = Some((dark, colors)),
        }
    }
    pub fn set_visible(&mut self, key: &str, rows: Range<usize>, cols: Range<usize>) {
        match self.command() {
            Engine::Local(vm) => vm.set_visible(key, rows, cols),
            Engine::Child(p) => {
                p.visible.insert(key.to_owned(), (rows.clone(), cols.clone()));
                p.options.visible.push((key.to_owned(), rows, cols));
            }
        }
    }
    pub fn next_wake(&self) -> Option<i64> {
        match &self.engine {
            Engine::Local(vm) => vm.next_wake(),
            Engine::Child(p) => p.wake,
        }
    }
    pub fn take_trace(&mut self) -> Vec<String> {
        match &mut self.engine {
            Engine::Local(vm) => vm.take_trace(),
            Engine::Child(p) => std::mem::take(&mut p.trace),
        }
    }
    /// Drain a successful event, callback or timer advance once. The
    /// next command, including a render, discards any unclaimed cues.
    pub fn take_tones(&mut self) -> Vec<Tone> {
        if !std::mem::take(&mut self.sound_turn) {
            return Vec::new();
        }
        match &mut self.engine {
            Engine::Local(vm) => vm.take_tones(),
            Engine::Child(p) => {
                if !p.tones.is_empty() && (p.cancel.load(Ordering::Acquire) || p.deadline.is_some_and(|end| Instant::now() >= end)) {
                    p.tones.clear();
                }
                std::mem::take(&mut p.tones)
            }
        }
    }
    pub fn open(&mut self) -> Res<()> {
        match self.command() {
            Engine::Local(vm) => vm.open(),
            Engine::Child(p) => done(p, Operation::Open),
        }
    }
    /// Run on open in the same host transaction as the first frame.
    /// The native window calls commit_window after validating the view.
    pub fn open_window(&mut self) -> Res<()> {
        match self.command() {
            Engine::Local(vm) => vm.open_window(),
            Engine::Child(p) => {
                if !p.state.is_null() {
                    return Err(error("Open a fresh window before rendering it."));
                }
                p.broker.startup.arm()?;
                done(p, Operation::Open).inspect_err(|_| p.abort_window())
            }
        }
    }

    pub fn commit_window(&mut self) -> Res<()> {
        match self.command() {
            Engine::Local(vm) => vm.commit_window(),
            Engine::Child(p) => p.commit_window(),
        }
    }

    pub fn abort_window(&mut self) {
        match self.command() {
            Engine::Local(vm) => vm.abort_window(),
            Engine::Child(p) => p.abort_window(),
        }
    }
    pub fn event(&mut self, name: &str, args: &[J]) -> Res<()> {
        self.turn(|engine| match engine {
            Engine::Local(vm) => vm.event(name, args),
            Engine::Child(p) => done(p, Operation::Event(name.into(), args.to_vec())),
        })
    }
    pub fn invoke(&mut self, id: u64, args: &[J]) -> Res<()> {
        self.turn(|engine| match engine {
            Engine::Local(vm) => vm.invoke(id, args),
            Engine::Child(p) => {
                let id = p.callback(id)?;
                done(p, Operation::Invoke(id, args.to_vec()))
            }
        })
    }
    pub fn advance(&mut self, millis: i64) -> Res<()> {
        self.turn(|engine| match engine {
            Engine::Local(vm) => vm.advance(millis),
            Engine::Child(p) => done(p, Operation::Advance(millis)),
        })
    }
    /// Older workers advance normally and return no measurements.
    pub fn advance_timed(&mut self, millis: i64) -> Res<Option<TaskTimings>> {
        self.turn(|engine| match engine {
            Engine::Local(vm) => vm.advance_timed(millis).map(Some),
            Engine::Child(p) if p.task_timings => match p.command(Operation::AdvanceTimed(millis))? {
                Output::Timings(times) => Ok(Some(times)),
                _ => Err(error("The worker did not return task timings.")),
            },
            Engine::Child(p) => done(p, Operation::Advance(millis)).map(|()| None),
        })
    }
    pub fn key(&mut self, key: &str, down: bool) -> Res<()> {
        self.turn(|engine| match engine {
            Engine::Local(vm) => vm.key(key, down),
            Engine::Child(p) => done(p, Operation::Key(key.into(), down)),
        })
    }
    pub fn setting(&mut self, name: &str, value: J) -> Res<()> {
        match self.command() {
            Engine::Local(vm) => vm.setting(name, value),
            Engine::Child(p) => done(p, Operation::Setting(name.into(), value)),
        }
    }
    pub fn settings(&mut self) -> Res<J> {
        match self.command() {
            Engine::Local(vm) => vm.settings(),
            Engine::Child(p) => value(p, Operation::Settings),
        }
    }
    pub fn run_check(&mut self, index: usize) -> Res<()> {
        let outcome = match self.command() {
            Engine::Local(vm) => vm.run_check(index),
            Engine::Child(p) => done(p, Operation::Check(index)),
        };
        self.passed = outcome.is_ok();
        outcome
    }

    /// Only a passing check on a disposable host can precede another
    /// case. Reading its trace does not affect eligibility.
    pub fn can_reset_check(&self) -> bool {
        self.passed
            && match &self.engine {
                Engine::Local(_) => true,
                Engine::Child(p) => p.can_reset_check(),
            }
    }

    /// Keep the program fixed and start a new isolated case. The caller
    /// supplies a fresh host and must install the case's files, limits,
    /// deadline and settings again. An error retires the process.
    pub fn reset_check(self, host: Box<dyn Host>, clock: i64, seed: u64, zone: &str, cancel: Arc<AtomicBool>) -> Res<Self> {
        if cancel.load(Ordering::Acquire) {
            return Err(error("The action was cancelled."));
        }
        if !self.can_reset_check() || !host.isolated() {
            return Err(error("A new check requires a passing case and a fresh isolated host."));
        }
        match self.engine {
            Engine::Child(p) => p.reset_check(host, clock, seed, zone, cancel).map(|p| Self::new(Engine::Child(Box::new(p)))),
            Engine::Local(vm) => {
                let program = vm.program().clone();
                drop(vm);
                Local::configured_with_cancel(program, host, clock, seed, zone, cancel).map(Self::local)
            }
        }
    }
    pub fn offer_from(&mut self, caller: &str, name: &str, args: &[J]) -> Res<J> {
        match self.command() {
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
        match self.command() {
            Engine::Local(vm) => vm.render(w, h),
            Engine::Child(p) => {
                p.broker.host.rendering(true);
                let result = p.command(Operation::Render(w, h)).and_then(|frame| match frame {
                    Output::Rendered { view, state } if state.is_object() => p.publish(Arc::unwrap_or_clone(view), state),
                    _ => Err(error("Expected a window description.")),
                });
                if result.is_ok() {
                    p.broker.host.rendering(false);
                } else {
                    p.broker.host.render_aborted();
                    p.abort_window();
                }
                result
            }
        }
    }

    /// The state paired with the most recent successful render.
    pub fn state(&self) -> J {
        match &self.engine {
            Engine::Local(vm) => vm.window_state(),
            Engine::Child(p) => p.state.clone(),
        }
    }
    pub fn restore_window(&mut self, state: &J) -> Res<()> {
        match self.command() {
            Engine::Local(vm) => vm.restore_window(state),
            Engine::Child(p) => {
                // Check the data owner's requirements before any private
                // input crosses the process boundary. Its source names
                // and filter identities stay in the parent.
                p.broker.reads.authorize(p.broker.host.as_mut(), state)?;
                let mut state = state.clone();
                if let Some(meta) = state.get_mut("$otalk").and_then(J::as_object_mut)
                    && meta.remove("sources").is_some()
                {
                    // The owner resolved any aliases before the copy.
                    meta.insert("reads".into(), serde_json::json!(p.broker.reads));
                }
                done(p, Operation::Restore(state, true))
            }
        }
    }
    /// Seed only authorized former keeps in a fresh window. Its open
    /// handler runs normally, including any startup timers.
    pub fn import_window(&mut self, state: &J) -> Res<()> {
        match self.command() {
            Engine::Local(vm) => vm.import_window(state),
            Engine::Child(p) => done(p, Operation::ImportWindow(state.clone())),
        }
    }
    pub fn transfer_window(&mut self, old: &Self) -> Res<()> {
        if let (Engine::Local(vm), Engine::Local(before)) = (self.command(), &old.engine) {
            return vm.transfer_window(before);
        }
        let (p, before) = (self.program(), old.program());
        if p.name != before.name {
            return Err(error("These revisions belong to different apps."));
        }
        let (clock, visible) = match &old.engine {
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
        matches!(&self.engine, Engine::Child(worker) if worker.stopped())
    }

    pub fn stop(&mut self) {
        match self.command() {
            Engine::Local(vm) => {
                vm.abort_window();
                vm.cancel_tasks();
            }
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
