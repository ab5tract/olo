//! One child per runtime. Only this parent sends commands, so two actions
//! cannot share a transaction or receive one another's replies.

use std::{
    collections::{HashMap, HashSet},
    io::{self, Read},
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
use otalk_lang::{Interface, Program};
use otalk_runtime::{Host, Node, Stop, View};
use serde_json::Value as J;

use crate::{
    broker::Broker,
    error,
    wire::{self, Answer, Command, Message, Operation, Options, Output, Start},
};

const TIMEOUT: Duration = Duration::from_secs(12);

/// Keep the bytes already read when a cancellation check interrupts a packet.
/// The parent waits here only while a worker has a request in flight.
struct Pending<'a> {
    socket: &'a UnixStream,
    end: Instant,
    cancel: &'a AtomicBool,
}

impl Read for Pending<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            if Instant::now() >= self.end {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.socket.read(buffer) {
                Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => continue,
                result => return result,
            }
        }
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
}

impl Process {
    pub fn launch(program: Arc<Program>, imports: Vec<Interface>, mut host: Box<dyn Host>, clock: i64, seed: u64, zone: &str) -> Result<Self, Stop> {
        host.validate(&program).map_err(error)?;
        if program.validate().is_err() || imports.len() > 128 || imports.iter().any(|i| i.validate().is_err()) {
            return Err(error("Invalid app or dependency. Recompile this revision."));
        }
        host.clock(clock);
        let start = Start { source: program.source.to_string(), ends: program.ends, imports, clock, seed, zone: zone.into(), isolated: host.isolated(), origins: host.origins() };
        let mut process = Self::spawn(Broker::new(host, program), clock).map_err(|_| error("Olo could not start the app worker."))?;
        wire::send(&mut process.socket, &start).map_err(|_| error("Olo could not send the app to its worker."))?;
        match process.collect()? {
            Output::Done => Ok(process),
            _ => Err(error("The app worker did not finish starting.")),
        }
    }

    fn spawn(broker: Broker, clock: i64) -> Result<Self> {
        let (socket, endpoint) = UnixStream::pair()?;
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        let child =
            Spawn::new(std::env::current_exe()?).arg("sandbox-init").env_clear().current_dir("/").stdin(Stdio::from(OwnedFd::from(endpoint))).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Ok(Self {
            callbacks: HashMap::new(),
            revision: NEXT.fetch_add(1, Ordering::Relaxed),
            broker,
            child: Some(child),
            socket,
            options: Options::default(),
            visible: HashMap::new(),
            cancel: Arc::default(),
            deadline: None,
            clock,
            trace: Vec::new(),
            wake: None,
            state: J::Null,
        })
    }

    pub fn callback(&self, id: u64) -> Result<u64, Stop> {
        self.callbacks.get(&id).copied().ok_or_else(|| error("This control has changed. Read the current view and try again."))
    }

    /// A child can number its callbacks from one. Reassign IDs before publishing
    /// the view so a reply intended for a retired worker cannot reach this one.
    pub fn publish(&mut self, mut view: View, state: J) -> Result<View, Stop> {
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
        self.state = state;
        self.callbacks = calls;
        Ok(view)
    }

    fn budget(&self) -> Duration {
        self.deadline.map_or(TIMEOUT, |end| end.saturating_duration_since(Instant::now()).min(TIMEOUT))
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
                    wire::send(&mut self.socket, &reply)?;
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
            error("The app worker stopped responding. The previous window is still available.")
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
        if let Some(clock) = self.options.clock {
            self.clock = clock;
        }
        if let Operation::Advance(delta) = op {
            if delta < 0 {
                return Err(error("A time interval cannot be negative."));
            }
            self.clock = self.clock.saturating_add(delta);
        }
        self.broker.host.clock(self.clock);
        let command =
            Command { op, options: std::mem::take(&mut self.options), budget_ms: self.deadline.map_or(300_000, |end| end.saturating_duration_since(Instant::now()).as_millis().min(300_000) as u64) };
        if wire::send(&mut self.socket, &command).is_err() {
            return Err(self.failed());
        }
        self.collect()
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
