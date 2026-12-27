//! One child per runtime. Only this parent sends commands, so two actions
//! cannot share a transaction or receive one another's replies.

use std::{
    collections::{HashMap, HashSet},
    io::{self, Read, Write},
    ops::Range,
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command as Spawn, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use otalk_lang::{Interface, Program, Span};
use otalk_runtime::{Host, Node, Stop, Tone, View};
use serde_json::Value as J;

use crate::{
    WindowBinding,
    broker::Broker,
    error,
    wire::{self, Answer, Command, Initialize, Message, Operation, Options, Output, Preparation, Start, WindowSource},
};

const TIMEOUT: Duration = Duration::from_secs(12);

fn startup_error(cause: &anyhow::Error, cancelled: &AtomicBool) -> Stop {
    if cancelled.load(Ordering::Acquire) {
        error("The action was cancelled.")
    } else if cause.is::<io::Error>() {
        error("The app worker could not start. Check available memory and process limits.")
    } else {
        error(format!("The app worker did not confirm protocol {}. Reopen the app with a compatible host.", wire::VERSION))
    }
}

/// Keep the bytes already read when a cancellation check interrupts a packet.
/// The parent waits here only while a worker has a request in flight.
struct Pending<'a> {
    socket: &'a UnixStream,
    end: Instant,
    cancel: &'a AtomicBool,
    binding_failed: Option<&'a AtomicBool>,
}

impl Pending<'_> {
    fn attempt(&mut self, mut action: impl FnMut(&mut &UnixStream) -> io::Result<usize>) -> io::Result<usize> {
        loop {
            if self.cancel.load(Ordering::Relaxed) || self.binding_failed.is_some_and(|failed| failed.load(Ordering::Acquire)) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            if Instant::now() >= self.end {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match action(&mut self.socket) {
                Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => continue,
                result => return result,
            }
        }
    }
}

// Startup runs off the looper. Reap a child that never reached the
// broker before returning an error to its caller.
struct Starting(Option<Child>);

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct Compiler {
    socket: UnixStream,
    child: Starting,
    peer: wire::Capabilities,
}

/// A fresh restricted child waiting for its first packet. No program,
/// settings, binding or window state has crossed the socket.
///
/// Start, consume and drop this handle on a worker thread. Dropping an
/// unused handle kills and reaps the child before returning.
pub struct PendingWindow(Compiler);

impl PendingWindow {
    pub fn start(cancel: &AtomicBool) -> Result<Self, Stop> {
        Self::start_until(cancel, None, Instant::now() + TIMEOUT)
    }

    fn start_until(cancel: &AtomicBool, failed: Option<&AtomicBool>, end: Instant) -> Result<Self, Stop> {
        if cancel.load(Ordering::Acquire) {
            return Err(error("The action was cancelled."));
        }
        let compiler = Compiler::start(cancel, failed, end, true, false)?;
        if cancel.load(Ordering::Acquire) {
            return Err(error("The action was cancelled."));
        }
        Ok(Self(compiler))
    }

    fn compile(self, source: &WindowSource, cancel: &AtomicBool, failed: &AtomicBool, end: Instant) -> Result<Compiler, Stop> {
        if self.0.peer.prepare_window {
            let mut pending = Pending { socket: &self.0.socket, cancel, binding_failed: Some(failed), end };
            wire::encode(source).map_err(crate::encoding_error)?.send(&mut pending).map_err(|e| startup_error(&e, cancel))?;
            let Preparation::Compiled =
                wire::receive(&mut pending).map_err(|_| if cancel.load(Ordering::Acquire) { error("The action was cancelled.") } else { error("The worker could not compile this window.") })?;
        }
        Ok(self.0)
    }
}

impl Compiler {
    fn start(cancel: &AtomicBool, binding_failed: Option<&AtomicBool>, end: Instant, prepare_window: bool, defer_empty_checks: bool) -> Result<Self, Stop> {
        let (socket, child) = Self::spawn().map_err(|e| startup_error(&e, cancel))?;
        let pending = Pending { socket: &socket, cancel, binding_failed, end };
        let peer = Self::negotiate(pending, prepare_window, defer_empty_checks)?;
        Ok(Self { socket, child, peer })
    }

    fn negotiate(mut pending: Pending<'_>, prepare_window: bool, defer_empty_checks: bool) -> Result<wire::Capabilities, Stop> {
        let cancel = pending.cancel;
        let mut peer = wire::announce(&mut pending, prepare_window, defer_empty_checks).and_then(|()| wire::agree(&mut pending)).map_err(|e| startup_error(&e, cancel))?;
        peer.prepare_window &= prepare_window;
        peer.defer_empty_checks &= defer_empty_checks;
        Ok(peer)
    }

    fn spawn() -> Result<(UnixStream, Starting)> {
        let (socket, endpoint) = UnixStream::pair()?;
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        socket.set_write_timeout(Some(Duration::from_millis(50)))?;
        let child =
            Spawn::new(std::env::current_exe()?).arg("sandbox-init").env_clear().current_dir("/").stdin(Stdio::from(OwnedFd::from(endpoint))).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        Ok((socket, Starting(Some(child))))
    }

    fn initialize(mut self, program: Arc<Program>, code: WindowSource, binding: WindowBinding, cancel: Arc<AtomicBool>) -> Result<Process, Stop> {
        if cancel.load(Ordering::Acquire) {
            return Err(error("The action was cancelled."));
        }
        let WindowBinding { mut host, clock, seed, zone } = binding;
        let isolated = host.isolated();
        let origins = host.origins();
        let check_origins = (isolated && self.peer.check_reset).then(|| origins.clone());
        let packet = if self.peer.prepare_window {
            wire::encode(&Initialize { clock, seed, zone, origins })
        } else {
            let WindowSource { source, ends, imports } = code;
            wire::encode(&Start { source, ends, imports, clock, seed, zone, isolated, origins })
        }
        .map_err(crate::encoding_error)?;
        host.clock(clock);
        let broker = Broker::new(host, program);
        let mut process = Process::connected(broker, clock, self.socket, self.child.0.take());
        process.cancel = cancel;
        process.check_origins = check_origins;
        process.defer_empty_checks = self.peer.defer_empty_checks;
        process.window_import = self.peer.window_import;
        process.task_timings = self.peer.task_timings;
        process.desktop_clock = self.peer.desktop_clock;
        process.supports_tones = self.peer.tones && !isolated;
        packet.send(&mut process.pending()).map_err(|_| error("Olo could not send the app to its worker."))?;
        match process.collect(false)? {
            Output::Done => Ok(process),
            _ => Err(error("The app worker did not finish starting.")),
        }
    }
}

impl Read for Pending<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.attempt(|socket| socket.read(buffer))
    }
}

impl Write for Pending<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.attempt(|socket| socket.write(buffer))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct Process {
    pub broker: Broker,
    child: Option<Child>,
    socket: UnixStream,
    pub options: Options,
    pub visible: HashMap<String, (Range<usize>, Range<usize>)>,
    pub wake: Option<i64>,
    pub cancel: Arc<AtomicBool>,
    pub deadline: Option<Instant>,
    pub clock: i64,
    pub trace: Vec<String>,
    pub tones: Vec<Tone>,
    pub state: J,
    callbacks: HashMap<u64, u64>,
    revision: u64,
    check_origins: Option<Vec<(Span, String)>>,
    defer_empty_checks: bool,
    window_import: bool,
    pub task_timings: bool,
    desktop_clock: bool,
    supports_tones: bool,
}

impl Process {
    pub fn launch(program: Arc<Program>, imports: Vec<Interface>, mut host: Box<dyn Host>, clock: i64, seed: u64, zone: &str, cancel: Arc<AtomicBool>) -> Result<Self, Stop> {
        if cancel.load(Ordering::Acquire) {
            return Err(error("The action was cancelled."));
        }
        host.set_cancel(cancel.clone());
        host.validate(&program).map_err(error)?;
        let code = Self::source(&program, imports)?;
        let defer = host.defer_empty_checks() && host.isolated();
        let compiler = Compiler::start(&cancel, None, Instant::now() + TIMEOUT, false, defer)?;
        compiler.initialize(program, code, WindowBinding { host, clock, seed, zone: zone.into() }, cancel)
    }

    fn source(program: &Program, imports: Vec<Interface>) -> Result<WindowSource, Stop> {
        if program.validate().is_err() || imports.len() > 128 || imports.iter().any(|i| i.validate().is_err()) {
            return Err(error("Invalid app or dependency. Recompile this revision."));
        }
        Ok(WindowSource { source: program.source.to_string(), ends: program.ends, imports })
    }

    pub fn window(pending: Option<PendingWindow>, program: Arc<Program>, imports: Vec<Interface>, cancel: Arc<AtomicBool>, bind: impl FnOnce(&[Interface]) -> Result<WindowBinding>) -> Result<Self> {
        ensure!(!cancel.load(Ordering::Acquire), "The action was cancelled.");
        let code = Self::source(&program, imports)?;
        ensure!(program.dependencies.iter().eq(code.imports.iter().map(|i| &i.app)), "The window imports changed. Recompile this revision.");
        let required = program.import_signatures();
        for import in &code.imports {
            if let Some(used) = required.get(import.app.as_ref()) {
                let provided = import.offer_signatures();
                ensure!(used.iter().all(|(name, signature)| provided.get(name) == Some(signature)), "The window imports changed. Recompile this revision.");
            }
        }
        let failed = AtomicBool::new(false);
        let (mut binding, compiler) = std::thread::scope(|scope| -> Result<_> {
            let worker = std::thread::Builder::new().name("otalk compiler".into()).spawn_scoped(scope, || {
                let end = Instant::now() + TIMEOUT;
                let window = match pending {
                    Some(window) => window,
                    None => PendingWindow::start_until(&cancel, Some(&failed), end)?,
                };
                window.compile(&code, &cancel, &failed, end)
            })?;
            let ready = bind(&code.imports);
            if ready.is_err() {
                failed.store(true, Ordering::Release);
            }
            let prepared = worker.join().map_err(|_| error("The window compiler stopped."))?;
            Ok((ready?, prepared?))
        })?;
        ensure!(!cancel.load(Ordering::Acquire), "The action was cancelled.");
        ensure!(!binding.host.isolated(), "A check needs a separate isolated runtime.");
        binding.host.set_cancel(cancel.clone());
        binding.host.validate(&program).map_err(error)?;
        Ok(compiler.initialize(program, code, binding, cancel)?)
    }

    fn connected(broker: Broker, clock: i64, socket: UnixStream, child: Option<Child>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            callbacks: HashMap::new(),
            check_origins: None,
            defer_empty_checks: false,
            window_import: false,
            task_timings: false,
            desktop_clock: false,
            supports_tones: false,
            revision: NEXT.fetch_add(1, Ordering::Relaxed),
            broker,
            child,
            socket,
            options: Options::default(),
            visible: HashMap::new(),
            cancel: Arc::default(),
            deadline: None,
            clock,
            trace: Vec::new(),
            tones: Vec::new(),
            wake: None,
            state: J::Null,
        }
    }

    pub fn can_reset_check(&self) -> bool {
        self.check_origins.is_some() && self.broker.idle() && !self.stopped() && !self.cancel.load(Ordering::Acquire)
    }

    pub fn reset_check(mut self, mut host: Box<dyn Host>, clock: i64, seed: u64, zone: &str, cancel: Arc<AtomicBool>) -> Result<Self, Stop> {
        let Some(origins) = self.check_origins.take() else { return Err(error("This worker cannot start another check.")) };
        host.set_cancel(cancel.clone());
        host.validate(&self.broker.program).map_err(error)?;
        if host.origins() != origins {
            return Err(error("The source owners changed. Start a fresh check worker."));
        }
        if self.defer_empty_checks && !host.defer_empty_checks() {
            return Err(error("This host needs a fresh worker to observe every check transaction."));
        }
        // Give the next case a new broker and command buffers. In particular
        // no file permission, pending write, callback or trace crosses over.
        let socket = self.socket.try_clone().map_err(|_| error("Olo could not reconnect to the check worker."))?;
        let broker = self.broker.next_check(host);
        let mut next = Self::connected(broker, clock, socket, self.child.take());
        next.window_import = self.window_import;
        next.task_timings = self.task_timings;
        next.desktop_clock = self.desktop_clock;
        next.defer_empty_checks = self.defer_empty_checks;
        drop(self);
        next.cancel = cancel;
        next.check_origins = Some(origins);
        match next.command(Operation::ResetCheck { clock, seed, zone: zone.to_owned() })? {
            Output::Done => Ok(next),
            _ => Err(error("The worker did not finish starting the next check.")),
        }
    }

    pub fn callback(&self, id: u64) -> Result<u64, Stop> {
        self.callbacks.get(&id).copied().ok_or_else(|| error("This control has changed. Read the current view and try again."))
    }

    /// A child can number its callbacks from one. Reassign IDs before publishing
    /// the view so a reply intended for a retired worker cannot reach this one.
    pub fn publish(&mut self, mut view: View, mut state: J) -> Result<View, Stop> {
        if self.broker.startup.pending() && view.nodes.is_empty() {
            return Err(error("This revision produced an empty window."));
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        fn visit(nodes: &mut [Node], keys: &mut HashSet<String>, calls: &mut HashMap<u64, u64>, source: &str, depth: usize) -> Result<(), Stop> {
            for n in nodes {
                if depth >= 64 || n.key.len() > 2048 || n.key.is_empty() || !keys.insert(n.key.clone()) || keys.len() > 12_000 || source.get(n.start as usize..n.end as usize).is_none() {
                    return Err(error("The worker returned an invalid control."));
                }
                let Some(kind) = otalk_lang::library::library().elements.iter().find(|e| e.name.as_ref() == n.kind) else {
                    return Err(error("The worker requested an unknown control."));
                };
                for (name, id) in &mut n.callbacks {
                    // The worker translates a grid pick to the source
                    // record. Only the grid callback crosses the wire.
                    let control = if kind.control == otalk_lang::bindings::Control::DataTable && name == "pick" { otalk_lang::bindings::Control::Table.element() } else { kind };
                    if !control.args.iter().any(|a| a.name.as_ref() == name && matches!(a.ty, otalk_lang::types::Type::Fn(..))) {
                        return Err(error("The worker returned an invalid control action."));
                    }
                    let public = NEXT.fetch_add(1, Ordering::Relaxed);
                    calls.insert(public, *id);
                    *id = public;
                }
                visit(&mut n.children, keys, calls, source, depth + 1)?;
            }
            Ok(())
        }
        let mut calls = HashMap::new();
        let p = &self.broker.program;
        visit(&mut view.nodes, &mut HashSet::new(), &mut calls, &p.source[..p.ends], 0)?;
        view.revision = self.revision;
        let Some(meta) = state.get_mut("$otalk").and_then(J::as_object_mut) else { return Err(error("The worker returned incomplete window state.")) };
        self.broker.reads.stamp(self.broker.host.as_ref(), meta);
        self.state = state;
        self.callbacks = calls;
        Ok(view)
    }

    fn budget(&self) -> Duration {
        self.deadline.map_or(TIMEOUT, |end| end.saturating_duration_since(Instant::now()).min(TIMEOUT))
    }

    fn pending(&self) -> Pending<'_> {
        Pending { socket: &self.socket, cancel: &self.cancel, binding_failed: None, end: Instant::now() + self.budget() }
    }

    fn read_answer(&mut self) -> Result<Answer> {
        let mut remaining = self.budget();
        for _ in 0..32768 {
            ensure!(!self.cancel.load(Ordering::Relaxed), "Cancelled.");
            remaining = remaining.min(self.budget());
            ensure!(!remaining.is_zero(), "The worker timed out.");
            let from = Instant::now();
            let msg: Message = wire::receive(&mut Pending { socket: &self.socket, cancel: &self.cancel, binding_failed: None, end: from + remaining })?;
            remaining = remaining.saturating_sub(from.elapsed());
            match msg {
                Message::Answer(out) => {
                    ensure!(self.broker.idle(), "The worker left a transaction open.");
                    return Ok(out);
                }
                Message::Call(req) => {
                    ensure!(!self.cancel.load(Ordering::Relaxed) && !self.budget().is_zero(), "Cancelled.");
                    let desktop = self.desktop_clock && matches!(req, wire::Request::Desktop(_));
                    let reply = match self.broker.route(req) {
                        Ok(wire::Response::Text(text)) if desktop => {
                            if let Some(at) = self.broker.files.as_ref().and_then(|files| files.desktop_clock()) {
                                self.clock = self.clock.max(at);
                                self.broker.host.clock(self.clock);
                                Ok(wire::Response::Desktop(text, self.clock))
                            } else {
                                Ok(wire::Response::Text(text))
                            }
                        }
                        reply => reply,
                    };
                    let packet = match wire::encode(&reply) {
                        Ok(packet) => packet,
                        Err(e) if e.is::<wire::TooLarge>() => wire::encode(&wire::Reply::Err(wire::TooLarge.to_string()))?,
                        Err(e) => return Err(e),
                    };
                    let mut pending = self.pending();
                    let from = Instant::now();
                    pending.end = pending.end.min(from + remaining);
                    packet.send(&mut pending)?;
                    remaining = remaining.saturating_sub(from.elapsed());
                }
            }
        }
        anyhow::bail!("The worker sent too many requests.");
    }
    fn failed(&mut self) -> Stop {
        self.stop();
        if self.cancel.load(Ordering::Relaxed) {
            error("The action was cancelled.")
        } else if self.budget().is_zero() {
            Stop { limit: true, ..error("The action exceeded its deadline.") }
        } else {
            error("The app worker stopped responding. Reopen the app before trying again.")
        }
    }

    fn collect(&mut self, sound: bool) -> Result<Output, Stop> {
        let answer = match self.read_answer() {
            Ok(a) => a,
            Err(_) => return Err(self.failed()),
        };
        if !answer.tones.is_empty() && (!sound || !self.supports_tones || self.broker.host.isolated() || answer.result.is_err()) {
            self.stop();
            return Err(error("Unexpected sound cues from the app worker."));
        }
        self.tones = answer.tones;
        self.trace = answer.trace;
        self.wake = answer.wake;
        answer.result
    }
    pub fn command(&mut self, op: Operation) -> Result<Output, Stop> {
        if !self.broker.startup.allows(matches!(op, Operation::Open), matches!(op, Operation::Render(..))) {
            return Err(error("Finish opening the window before starting another action."));
        }
        if matches!(op, Operation::ImportWindow(_)) && !self.window_import {
            return Err(error("Reopen the app with a worker that can import saved window values."));
        }
        if self.child.is_none() {
            return Err(error("The app worker stopped. Reopen the app."));
        }
        if self.cancel.load(Ordering::Relaxed) {
            return Err(error("The action was cancelled."));
        }
        if self.budget().is_zero() {
            return Err(Stop { limit: true, ..error("The action exceeded its deadline.") });
        }
        self.broker.checking = matches!(op, Operation::Check(_));
        if self.broker.checking && !self.broker.host.isolated() {
            return Err(error("A check needs an isolated host."));
        }
        let mut clock = self.options.clock.unwrap_or(self.clock);
        if let Operation::Advance(delta) | Operation::AdvanceTimed(delta) = op {
            if delta < 0 {
                return Err(error("A time interval cannot be negative."));
            }
            clock = clock.saturating_add(delta);
        }
        let sound = op.may_sound();
        let command =
            Command { op, options: std::mem::take(&mut self.options), budget_ms: self.deadline.map_or(300_000, |end| end.saturating_duration_since(Instant::now()).as_millis().min(300_000) as u64) };
        let packet = wire::encode(&command).map_err(|e| {
            self.options = command.options;
            crate::encoding_error(e)
        })?;
        self.clock = clock;
        self.broker.host.clock(clock);
        if packet.send(&mut self.pending()).is_err() {
            return Err(self.failed());
        }
        self.collect(sound)
    }

    pub fn stopped(&self) -> bool {
        self.child.is_none()
    }

    pub fn abort_window(&mut self) {
        if self.broker.startup.pending() {
            self.stop();
            self.callbacks.clear();
            self.state = J::Null;
            self.wake = None;
        }
    }

    pub fn commit_window(&mut self) -> Result<(), Stop> {
        if !self.broker.startup.pending() {
            return Ok(());
        }
        if self.state.is_null() {
            self.abort_window();
            return Err(error("The first window picture is incomplete."));
        }
        if self.cancel.load(Ordering::Acquire) || self.budget().is_zero() || !self.child.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None))) {
            let failure = self.failed();
            self.abort_window();
            return Err(failure);
        }
        self.broker.startup.commit(self.broker.host.as_mut()).inspect_err(|_| self.abort_window())
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            // Drop can run on a window looper when a revision retires.
            // The reaper owns the process handle until wait completes.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        self.broker.abort();
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_greeting_is_not_a_version_mismatch() {
        let cancelled = AtomicBool::new(false);
        let lost = anyhow::Error::new(io::Error::from(io::ErrorKind::UnexpectedEof));
        assert!(startup_error(&lost, &cancelled).say.contains("memory"));
        assert!(startup_error(&anyhow::anyhow!("Incompatible worker protocol."), &cancelled).say.contains("protocol"));
        cancelled.store(true, Ordering::Release);
        assert!(startup_error(&lost, &cancelled).say.contains("cancelled"));
    }

    #[test]
    fn only_a_negotiated_live_action_can_return_sound() {
        struct Adapter(bool);
        impl Host for Adapter {
            fn isolated(&self) -> bool {
                self.0
            }
        }
        let app = r#"app Timer { view { Text("Remaining") } }"#;
        let program = Arc::new(otalk_lang::compile(otalk_lang::Inputs { app, ..Default::default() }).unwrap());
        for (negotiated, isolated, action, failed) in [(true, false, true, false), (false, false, true, false), (true, true, true, false), (true, false, false, false), (true, false, true, true)] {
            let broker = Broker::new(Box::new(Adapter(isolated)), program.clone());
            let (socket, mut worker) = UnixStream::pair().unwrap();
            let mut host = Process::connected(broker, 0, socket, None);
            host.supports_tones = negotiated;
            let quiet = Tone { wave: "quiet".into(), from: 0., to: 0., length_ms: 0, volume: 0., delay_ms: 0 };
            let result = if failed { Err(error("Aborted.")) } else { Ok(Output::Done) };
            wire::send(&mut worker, &Message::Answer(Answer { result, wake: None, trace: vec![], tones: vec![quiet.clone()] })).unwrap();
            if negotiated && !isolated && action && !failed {
                assert!(host.collect(action).is_ok());
                assert_eq!(host.tones, [quiet]);
            } else {
                let Some(reason) = host.collect(action).err() else { panic!("Unexpected sound from a worker") };
                assert!(reason.say.contains("Unexpected sound"), "{reason}");
                assert!(host.tones.is_empty());
            }
        }
    }

    #[test]
    fn a_lost_worker_rolls_back_only_uncommitted_work() {
        #[derive(Default)]
        struct Writes {
            commits: u32,
            rollbacks: u32,
        }
        struct Recorder(Arc<std::sync::Mutex<Writes>>);
        impl Host for Recorder {
            fn commit(&mut self) -> Result<(), String> {
                self.0.lock().unwrap().commits += 1;
                Ok(())
            }
            fn rollback(&mut self) {
                self.0.lock().unwrap().rollbacks += 1;
            }
        }

        let app = r#"app Log { view { Text("Saved") } }"#;
        let p = Arc::new(otalk_lang::compile(otalk_lang::Inputs { app, ..Default::default() }).unwrap());
        for committed in [false, true] {
            let writes = Arc::new(std::sync::Mutex::new(Writes::default()));
            let broker = Broker::new(Box::new(Recorder(writes.clone())), p.clone());
            let (socket, mut worker) = UnixStream::pair().unwrap();
            let mut host = Process::connected(broker, 0, socket, None);
            wire::send(&mut worker, &Message::Call(wire::Request::Begin(1))).unwrap();
            if committed {
                wire::send(&mut worker, &Message::Call(wire::Request::Commit)).unwrap();
            }
            worker.shutdown(std::net::Shutdown::Write).unwrap();
            assert!(host.collect(false).is_err());
            host.stop();
            assert_eq!(writes.lock().unwrap().commits, u32::from(committed));
            assert_eq!(writes.lock().unwrap().rollbacks, u32::from(!committed));
        }
    }

    #[test]
    fn a_pending_window_exchanges_only_the_greeting() {
        let cancel = AtomicBool::new(false);
        let (socket, mut worker) = UnixStream::pair().unwrap();
        let pending = Pending { socket: &socket, end: Instant::now() + TIMEOUT, cancel: &cancel, binding_failed: None };
        wire::announce(&mut worker, true, true).unwrap();
        let peer = Compiler::negotiate(pending, true, false).unwrap();
        assert!(peer.prepare_window && !peer.defer_empty_checks);
        let request = wire::agree(&mut worker).unwrap();
        assert!(request.prepare_window && !request.defer_empty_checks);
        let window = PendingWindow(Compiler { socket, child: Starting(None), peer });
        worker.set_nonblocking(true).unwrap();
        assert_eq!(worker.read(&mut [0]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        let code = WindowSource { source: "app Example {}".into(), ends: 14, imports: vec![] };
        wire::send(&mut worker, &Preparation::Compiled).unwrap();
        let compiler = window.compile(&code, &cancel, &AtomicBool::new(false), Instant::now() + TIMEOUT).unwrap();
        assert_eq!(wire::receive::<WindowSource>(&mut worker).unwrap().source, code.source);
        assert_eq!(worker.read(&mut [0]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        drop(compiler);
    }

    #[test]
    fn an_older_window_worker_waits_for_the_original_start() {
        struct Live;
        impl Host for Live {}
        let app = r#"app Legacy { view { Text("Ready") } }"#;
        let program = Arc::new(otalk_lang::compile(otalk_lang::Inputs { app, ..Default::default() }).unwrap());
        let code = Process::source(&program, vec![]).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let (socket, mut worker) = UnixStream::pair().unwrap();
        let pending = Pending { socket: &socket, end: Instant::now() + TIMEOUT, cancel: &cancel, binding_failed: None };
        wire::announce(&mut worker, false, false).unwrap();
        let peer = Compiler::negotiate(pending, true, false).unwrap();
        assert!(!peer.prepare_window && wire::agree(&mut worker).unwrap().prepare_window);
        let window = PendingWindow(Compiler { socket, child: Starting(None), peer });
        let compiler = window.compile(&code, &cancel, &AtomicBool::new(false), Instant::now() + TIMEOUT).unwrap();
        worker.set_nonblocking(true).unwrap();
        assert_eq!(worker.read(&mut [0]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        worker.set_nonblocking(false).unwrap();
        let binding = WindowBinding { host: Box::new(Live), clock: 25, seed: 91, zone: "UTC".into() };
        wire::send(&mut worker, &Message::Answer(Answer { result: Ok(Output::Done), wake: None, trace: vec![], tones: vec![] })).unwrap();
        let vm = compiler.initialize(program, code, binding, cancel).unwrap();
        let start: Start = wire::receive(&mut worker).unwrap();
        assert_eq!(start.source, app);
        assert_eq!((start.clock, start.seed, start.isolated), (25, 91, false));
        drop(vm);
    }

    #[test]
    fn cancellation_does_not_need_another_worker_reply() {
        let (socket, _peer) = UnixStream::pair().unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut input = Pending { socket: &socket, end: Instant::now() + TIMEOUT, cancel: &cancelled, binding_failed: None };
        std::thread::scope(|s| {
            s.spawn(|| cancelled.store(true, Ordering::Release));
            assert_eq!(input.read(&mut [0u8; 1]).unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        });
        let failed = AtomicBool::new(false);
        cancelled.store(false, Ordering::Release);
        input.binding_failed = Some(&failed);
        std::thread::scope(|s| {
            s.spawn(|| failed.store(true, Ordering::Release));
            assert_eq!(input.read(&mut [0u8; 1]).unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        });
    }
}
