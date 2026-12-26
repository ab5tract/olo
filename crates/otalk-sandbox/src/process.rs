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
use otalk_runtime::{Host, Node, Stop, View};
use serde_json::Value as J;

use crate::{
    broker::Broker,
    error,
    wire::{self, Answer, Command, Message, Operation, Options, Output, Start},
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
}

impl Pending<'_> {
    fn attempt(&mut self, mut action: impl FnMut(&mut &UnixStream) -> io::Result<usize>) -> io::Result<usize> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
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
    pub state: J,
    callbacks: HashMap<u64, u64>,
    revision: u64,
    check_origins: Option<Vec<(Span, String)>>,
    window_import: bool,
    pub task_timings: bool,
}

impl Process {
    pub fn launch(program: Arc<Program>, imports: Vec<Interface>, mut host: Box<dyn Host>, clock: i64, seed: u64, zone: &str, cancel: Arc<AtomicBool>) -> Result<Self, Stop> {
        if cancel.load(Ordering::Acquire) {
            return Err(error("The action was cancelled."));
        }
        host.set_cancel(cancel.clone());
        host.validate(&program).map_err(error)?;
        if program.validate().is_err() || imports.len() > 128 || imports.iter().any(|i| i.validate().is_err()) {
            return Err(error("Invalid app or dependency. Recompile this revision."));
        }
        host.clock(clock);
        let start = Start { source: program.source.to_string(), ends: program.ends, imports, clock, seed, zone: zone.into(), isolated: host.isolated(), origins: host.origins() };
        let mut process = Self::spawn(Broker::new(host, program), clock).map_err(|e| startup_error(&e, &cancel))?;
        process.cancel = cancel;
        let mut pending = process.pending();
        let capabilities = wire::announce(&mut pending).and_then(|()| wire::agree(&mut pending)).map_err(|e| startup_error(&e, &process.cancel))?;
        wire::encode(&start).map_err(crate::encoding_error)?.send(&mut pending).map_err(|_| error("Olo could not send the app to its worker."))?;
        if start.isolated && capabilities.check_reset {
            process.check_origins = Some(start.origins);
        }
        process.window_import = capabilities.window_import;
        process.task_timings = capabilities.task_timings;
        match process.collect()? {
            Output::Done => Ok(process),
            _ => Err(error("The app worker did not finish starting.")),
        }
    }

    fn spawn(broker: Broker, clock: i64) -> Result<Self> {
        let (socket, endpoint) = UnixStream::pair()?;
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        socket.set_write_timeout(Some(Duration::from_millis(50)))?;
        let child =
            Spawn::new(std::env::current_exe()?).arg("sandbox-init").env_clear().current_dir("/").stdin(Stdio::from(OwnedFd::from(endpoint))).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        Ok(Self::connected(broker, clock, socket, Some(child)))
    }

    fn connected(broker: Broker, clock: i64, socket: UnixStream, child: Option<Child>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            callbacks: HashMap::new(),
            check_origins: None,
            window_import: false,
            task_timings: false,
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
        // Give the next case a new broker and command buffers. In particular
        // no file permission, pending write, callback or trace crosses over.
        let broker = Broker::new(host, self.broker.program.clone());
        let socket = self.socket.try_clone().map_err(|_| error("Olo could not reconnect to the check worker."))?;
        let mut next = Self::connected(broker, clock, socket, self.child.take());
        next.window_import = self.window_import;
        next.task_timings = self.task_timings;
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
                    if !kind.args.iter().any(|a| a.name.as_ref() == name && matches!(a.ty, otalk_lang::types::Type::Fn(..))) {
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
        Pending { socket: &self.socket, cancel: &self.cancel, end: Instant::now() + self.budget() }
    }

    fn read_answer(&mut self) -> Result<Answer> {
        let mut remaining = self.budget();
        for _ in 0..32768 {
            ensure!(!self.cancel.load(Ordering::Relaxed), "Cancelled.");
            remaining = remaining.min(self.budget());
            ensure!(!remaining.is_zero(), "The worker timed out.");
            let from = Instant::now();
            let msg: Message = wire::receive(&mut Pending { socket: &self.socket, cancel: &self.cancel, end: from + remaining })?;
            remaining = remaining.saturating_sub(from.elapsed());
            match msg {
                Message::Answer(out) => {
                    ensure!(self.broker.idle(), "The worker left a transaction open.");
                    return Ok(out);
                }
                Message::Call(req) => {
                    ensure!(!self.cancel.load(Ordering::Relaxed) && !self.budget().is_zero(), "Cancelled.");
                    let reply = self.broker.route(req);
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

    fn collect(&mut self) -> Result<Output, Stop> {
        let answer = match self.read_answer() {
            Ok(a) => a,
            Err(_) => return Err(self.failed()),
        };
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
        self.collect()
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
            assert!(host.collect().is_err());
            host.stop();
            assert_eq!(writes.lock().unwrap().commits, u32::from(committed));
            assert_eq!(writes.lock().unwrap().rollbacks, u32::from(!committed));
        }
    }

    #[test]
    fn cancellation_does_not_need_another_worker_reply() {
        let (socket, _peer) = UnixStream::pair().unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut input = Pending { socket: &socket, end: Instant::now() + TIMEOUT, cancel: &cancelled };
        std::thread::scope(|s| {
            s.spawn(|| cancelled.store(true, Ordering::Release));
            assert_eq!(input.read(&mut [0u8; 1]).unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        });
    }
}
