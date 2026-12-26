//! Run each suite in source order. Independent suites share a bounded queue.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, OnceLock, atomic::Ordering, mpsc};
use std::thread;
use std::time::Instant;

use otalk_lang::Program;
use serde::Serialize;

use crate::{Evidence, Fixture, Inputs, Options, Report, Status, StopFlag, host::isolated};

const MAX_CHECKS: usize = 4096;

#[derive(Clone, Debug, Serialize)]
pub struct Progress {
    pub rule: String,
    pub name: String,
    pub done: usize,
    pub total: usize,
    pub status: Option<Status>,
}

pub struct Job {
    pub progress: mpsc::Receiver<Progress>,
    cancel: StopFlag,
    result: mpsc::Receiver<Report>,
    finished: bool,
}

impl Job {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn wait(mut self) -> Report {
        let report = self.result.recv().expect("the worker sends one report");
        self.finished = true;
        report
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if !self.finished {
            self.cancel();
        }
    }
}

struct Work {
    program: Arc<Program>,
    options: Options,
    deadline: Instant,
    progress: mpsc::SyncSender<Progress>,
    result: mpsc::SyncSender<Report>,
}

impl Work {
    fn report(&self, issue: Option<String>) -> Report {
        Report { inputs: Inputs::new(&self.program, &self.options), evidence: vec![], issue, cached: false }
    }

    fn status(&self) -> Option<Status> {
        if self.options.cancel.load(Ordering::Relaxed) {
            Some(Status::Cancelled)
        } else if Instant::now() >= self.deadline {
            Some(Status::TimedOut)
        } else {
            None
        }
    }

    fn check(&self, index: usize, fixture: &Fixture) -> Evidence {
        let p = &self.program;
        let c = &p.checks[index];
        let mut proof = Evidence {
            rule: c.line.to_string(),
            name: c.how.to_string(),
            check: c.at.of(&p.source).to_owned(),
            starts_at: c.at.start,
            status: Status::Inconclusive,
            trace: vec![],
            effects: vec![],
            assertion: None,
            actual: None,
            span: None,
        };
        if let Some(status) = self.status() {
            proof.status = status;
            return proof;
        }
        let options = &self.options;
        match isolated(p.clone(), fixture, &options.dependencies, options.cancel.clone(), self.deadline) {
            Err(error) => proof.actual = Some(error.to_string()),
            Ok((mut app, recording)) => {
                match app.run_check(index) {
                    Ok(()) => proof.status = Status::Passed,
                    Err(stop) => {
                        proof.actual = Some(stop.say);
                        proof.span = Some([stop.at.start, stop.at.end]);
                        if stop.expected {
                            proof.status = Status::Failed;
                            proof.assertion = Some(stop.at.of(&p.source).to_owned());
                        }
                    }
                }
                proof.trace = app.take_trace();
                if proof.status == Status::Passed && !proof.trace.iter().any(|s| s.starts_with("expect at bytes ")) {
                    proof.status = Status::Inconclusive;
                    proof.actual = Some("No assertion ran.".into());
                }
                proof.effects = recording.take();
            }
        }
        if let Some(status) = self.status() {
            proof.status = status;
        }
        proof
    }

    fn perform(&self, cache: &Mutex<Option<Report>>) -> Report {
        let mut report = self.report(None);
        let p = &self.program;
        let options = &self.options;
        let rules = &options.rules;
        if p.checks.len() > MAX_CHECKS {
            report.issue = Some(format!("A suite can run at most {MAX_CHECKS} checks."));
            return report;
        }
        if let Some(rule) = rules.iter().find(|s| !p.checks.iter().any(|c| c.line.as_ref() == s.as_str())) {
            report.issue = Some(format!("No check covers “{rule}”."));
            return report;
        }
        let selected: Vec<_> = p.checks.iter().enumerate().filter(|(_, c)| rules.is_empty() || rules.iter().any(|s| s == c.line.as_ref())).map(|(i, _)| i).collect();
        if selected.is_empty() {
            report.issue = Some("This app has no checks.".into());
            return report;
        }
        if rules.is_empty()
            && !options.rerun
            && self.status().is_none()
            && let Some(last) = cache.lock().unwrap().as_ref().filter(|r| r.inputs == report.inputs)
        {
            report = last.clone();
            report.cached = true;
            return report;
        }
        let fixture = Fixture { clock: options.clock, seed: options.seed, timezone: options.timezone.clone(), settings: options.settings.clone(), ..Default::default() };
        let mut bytes = 0usize;
        for (done, &index) in selected.iter().enumerate() {
            let c = &p.checks[index];
            let progress = Progress { rule: c.line.to_string(), name: c.how.to_string(), done, total: selected.len(), status: None };
            let _ = self.progress.try_send(progress.clone());
            let proof = self.check(index, &fixture);
            let _ = self.progress.try_send(Progress { done: done + 1, status: Some(proof.status), ..progress });
            bytes += serde_json::to_vec(&proof).map_or(usize::MAX / 2, |bytes| bytes.len());
            if bytes > 8_388_608 {
                report.issue = Some("The suite produced over 8 MiB of evidence.".into());
                break;
            }
            let stopped = matches!(proof.status, Status::TimedOut | Status::Cancelled);
            report.evidence.push(proof);
            if stopped {
                break;
            }
        }
        if rules.is_empty() && report.passed() {
            *cache.lock().unwrap() = Some(report.clone());
        }
        report
    }
}

#[derive(Clone)]
pub struct Runner {
    queue: mpsc::SyncSender<Work>,
}

impl Default for Runner {
    fn default() -> Self {
        static RUNNER: OnceLock<Runner> = OnceLock::new();
        RUNNER.get_or_init(|| Self::new(thread::available_parallelism().map_or(2, usize::from).min(4))).clone()
    }
}

impl Runner {
    /// The workers sleep on the channel. Closing the last sender retires them.
    pub fn new(workers: usize) -> Self {
        let (queue, receiver) = mpsc::sync_channel::<Work>(32);
        let receiver = Arc::new(Mutex::new(receiver));
        let cache = Arc::new(Mutex::new(None));
        for i in 0..workers.clamp(1, 8) {
            let (receiver, cache) = (receiver.clone(), cache.clone());
            let worker = thread::Builder::new().name(format!("otalk check {i}")).stack_size(8 << 20);
            if worker
                .spawn(move || {
                    loop {
                        let work = receiver.lock().unwrap().recv();
                        let Ok(work) = work else { break };
                        let report = catch_unwind(AssertUnwindSafe(|| work.perform(&cache))).unwrap_or_else(|_| work.report(Some("The check worker stopped unexpectedly.".into())));
                        let _ = work.result.send(report);
                    }
                })
                .is_err()
            {
                break;
            }
        }
        Self { queue }
    }

    /// A full queue yields an explicit failure without blocking the caller.
    pub fn submit(&self, program: Arc<Program>, options: Options) -> Job {
        let (tx, result) = mpsc::sync_channel(1);
        let (updates, progress) = mpsc::sync_channel(2 * program.checks.len().min(MAX_CHECKS));
        let cancel = options.cancel.clone();
        let now = Instant::now();
        let deadline = now.checked_add(options.timeout).unwrap_or(now);
        let work = Work { program, options, deadline, progress: updates, result: tx };
        if let Err(mpsc::TrySendError::Full(work) | mpsc::TrySendError::Disconnected(work)) = self.queue.try_send(work) {
            let _ = work.result.send(work.report(Some("No check worker is available. Try again.".into())));
        }
        Job { progress, cancel, result, finished: false }
    }

    pub fn run(&self, program: Arc<Program>, options: &Options) -> Report {
        self.submit(program, options.clone()).wait()
    }
}

pub fn run(program: Arc<Program>) -> Report {
    Runner::default().run(program, &Options::default())
}
