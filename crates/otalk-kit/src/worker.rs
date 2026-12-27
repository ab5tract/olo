//! VM turns run in order. A queued click names a control, never a
//! callback slot that another render could already have replaced.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::PathBuf,
    sync::{Arc, atomic::Ordering, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::catalog::Catalog;
use anyhow::{Context as _, Result, anyhow, ensure};
use olo_kit::{palette, store};
use otalk_lang::facts::fingerprint;
use otalk_package::Registry;
use otalk_runtime::{Tone, View};
use otalk_sandbox::{PendingWindow, Runtime};
use serde_json::{Value, json};

use crate::{
    Offer, Options, WindowStart,
    access::Denied,
    assets::Assets,
    bridge::{Snapshot, gestures},
    files::{Cancellation, Choices},
};

// Preview actions belong to the sample. A sample cannot name the
// parent window, take the keyboard, or claim Return as a default action.
fn prepare_sample(nodes: &mut [otalk_runtime::Node]) {
    for n in nodes {
        if n.props.get("secret") == Some(&Value::Bool(true)) {
            // The trusted preview has a terminal beside it. Never let a
            // sample ask for a password or show its starting value there.
            n.kind = "Text".into();
            n.callbacks.clear();
            n.children.clear();
            n.props.retain(|key, _| matches!(key.as_str(), "away" | "hidden"));
            n.props.insert("content".into(), json!("Protected field unavailable in preview"));
            continue;
        }
        n.props.remove("focus");
        if n.kind == "Button" && n.props.get("kind").and_then(Value::as_str) == Some("main") {
            n.props.remove("kind");
        }
        prepare_sample(&mut n.children);
    }
}

pub(crate) enum Task {
    Open,
    Refresh,
    CheckAccess,
    Disconnected,
    Action { key: String, kind: String, name: &'static str, args: Vec<Value>, guard: gestures::Guard, owner: Option<Arc<()>> },
    Edit { key: String, kind: String, secret: bool, deferred: bool, text: Option<String> },
    Event(&'static str, Vec<Value>),
    Native { host: crate::Foundation, owner: Arc<()>, binding: std::sync::Weak<()>, event: String },
    Offer(Offer),
    Files { paths: Vec<PathBuf>, dropped: bool },
    Visible { key: String, rows: Range<usize>, columns: Range<usize> },
    Stage(u64, Box<Worker>),
}

impl Task {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Refresh => "refresh",
            Self::CheckAccess => "access",
            Self::Disconnected => "disconnected",
            Self::Action { .. } | Self::Edit { .. } => "action",
            Self::Event(..) | Self::Native { .. } => "event",
            Self::Offer(_) => "offer",
            Self::Files { .. } => "files",
            Self::Visible { .. } => "visible",
            Self::Stage(..) => "stage",
        }
    }

    pub(crate) fn turn(&self) -> Option<u64> {
        match self {
            Self::Stage(turn, _) => Some(*turn),
            _ => None,
        }
    }

    pub(crate) fn coalesces(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Refresh, Self::Refresh) => true,
            (Self::CheckAccess, Self::CheckAccess) => true,
            (Self::Visible { key, .. }, Self::Visible { key: next, .. }) => key == next,
            _ => false,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Picture {
    pub(crate) owner: Arc<()>,
    pub(crate) transient: bool,
    pub(crate) previews: Arc<std::collections::HashMap<String, Arc<olo_kit::RenderImage>>>,
    pub(crate) view: Arc<View>,
    pub(crate) state: Arc<Value>,
    pub(crate) events: Arc<BTreeSet<String>>,
    pub(crate) revision: String,
    pub(crate) next_wake: Option<i64>,
    pub(crate) sensitive: bool,
}

pub(crate) struct Worker {
    identity: Arc<()>,
    vm: Runtime,
    files: Option<Choices>,
    assets: Option<Assets>,
    revision: String,
    events: Arc<BTreeSet<String>>,
    shown: Arc<View>,
    clock: i64,
    inspector: Option<Inspector>,
    catalog: Catalog,
    pub(crate) build_span: Option<(u64, u64)>,
    pub(crate) used_pending: bool,
    coordinated: bool,
    sensitive: bool,
}

pub(crate) enum Opening {
    Window,
    Watch,
    Coordinated(Option<Starting<PendingWindow>>),
}

/// Each participant can start one empty child while its queue is paused.
/// If the child is late or startup failed, the build takes its normal path.
pub(crate) struct Starting<T: Send + 'static>(Option<mpsc::Receiver<T>>);

impl<T: Send + 'static> Starting<T> {
    pub(crate) fn launch(start: impl FnOnce() -> Option<T> + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        olo_kit::app_kit::pool::run(move || {
            if let Some(value) = start() {
                let _ = tx.send(value);
            }
        })
        .detach();
        Self(Some(rx))
    }

    fn take(mut self) -> Option<T> {
        self.0.take()?.try_recv().ok()
    }
}

impl<T: Send + 'static> Drop for Starting<T> {
    fn drop(&mut self) {
        if let Some(rx) = self.0.take() {
            // The looper may abandon the vote before publication. Reaping
            // a child already waiting in the channel belongs on a worker.
            olo_kit::app_kit::pool::run(move || drop(rx)).detach();
        }
    }
}

pub(crate) struct Completed {
    pub(crate) sounds: [Vec<Tone>; 2],
    pub(crate) worker: Option<Box<Worker>>,
    pub(crate) size: (f32, f32),
    pub(crate) result: Result<Picture, String>,
    pub(crate) candidate: Option<Box<Worker>>,
    pub(crate) initial: Option<Arc<Snapshot>>,
    pub(crate) activate: bool,
    pub(crate) denied: Option<Denied>,
}

pub(crate) type Notify = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct Request {
    pub(crate) worker: Option<Box<Worker>>,
    pub(crate) task: Task,
    pub(crate) options: Arc<Options>,
    pub(crate) id: u64,
    pub(crate) stop: Cancellation,
    pub(crate) size: (f32, f32),
    pub(crate) palette: Arc<palette::Palette>,
    pub(crate) probe: Option<crate::timing::Probe>,
    pub(crate) notify: Notify,
    pub(crate) first_open: bool,
    pub(crate) sensitive: bool,
    pub(crate) pending: Option<Arc<Snapshot>>,
}

impl Request {
    pub(crate) fn run(mut self) -> Completed {
        let mut probe = self.probe.take();
        if let Some(p) = &mut probe {
            p.start();
        }
        let mut sounds = [Vec::new(), Vec::new()];
        let mut initial = None;
        let mut candidate = None;
        let mut activate = false;
        let mut denied = None;
        let mut opening = false;
        let disconnected = matches!(self.task, Task::Disconnected);
        let mut check = |vm: &Worker| -> Result<()> {
            denied = if disconnected { Some(Denied::disconnected(&vm.revision)) } else { Denied::check(self.options.access.as_deref(), &vm.revision) };
            ensure!(denied.is_none(), "Access required.");
            Ok(())
        };
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Picture> {
            let task = self.task;
            let (w, h) = self.size;
            let mut start = |vm: &mut Worker| -> Result<()> {
                initial = match &self.pending {
                    Some(s) => Some(s.clone()),
                    None if self.first_open => self.options.read_draft(self.id)?.map(Arc::new),
                    None => None,
                };
                // Restoring a snapshot does not run the opening action.
                // A fresh open cannot commit before the other windows vote.
                ensure!(!vm.coordinated || initial.is_some(), "Finish opening this window before updating it.");
                if initial.is_none()
                    && self.first_open
                    && !self.options.private
                    && !self.options.preview
                    && self.options.access.as_ref().is_none_or(|hooks| hooks.review.is_some())
                    && let Some(import) = &self.options.import
                {
                    import(self.id, &mut vm.vm)?;
                }
                opening = initial.is_none() && !self.options.preview;
                vm.start(&self.palette, initial.as_deref(), opening)
            };
            let (vm, switching) = match task {
                Task::Open => {
                    ensure!(!self.sensitive, "This protected window can’t reopen.");
                    // A first launch binds the app to its store in build().
                    // Check that binding before reading a saved window.
                    let before = self.options.revision()?;
                    let vm = self.worker.insert(Worker::build(&self.options, self.id, Opening::Window, before, &self.stop, self.notify)?);
                    check(vm)?;
                    ensure!(!self.stop.stop.load(Ordering::Relaxed), "Opening the window was cancelled.");
                    start(vm)?;
                    (vm, false)
                }
                Task::Stage(_, next) => {
                    ensure!(!self.sensitive, "Close the protected window before updating.");
                    let vm = candidate.insert(next);
                    check(vm)?;
                    if let Some(old) = self.worker.as_ref().filter(|w| !w.shown.nodes.is_empty()) {
                        ensure!(!old.sensitive, "Close the protected window before updating.");
                        // State copied across revisions can still include
                        // text derived from a previous folder or process.
                        if old.used_desktop()
                            && let Some(files) = &vm.files
                        {
                            files.used_desktop.store(true, Ordering::Relaxed);
                        }
                        vm.vm.transfer_window(&old.vm)?;
                        vm.clock = old.clock;
                    } else {
                        start(vm)?;
                    }
                    (vm, true)
                }
                Task::Offer(offer) => {
                    let vm = self.worker.as_mut().context("The window worker stopped.")?;
                    if let Err(error) = check(vm) {
                        let _ = offer.reply.send(Err(error.to_string()));
                        return Err(error);
                    }
                    let declared = vm.vm.program().offers.iter().any(|o| o.acts == offer.acts && o.name.as_ref() == offer.action && o.params.len() == offer.args.len());
                    let answer = if vm.revision != offer.revision || !declared {
                        Err("The recipient changed. Request the offer again.".into())
                    } else {
                        (offer.authorize)().and_then(|()| vm.vm.offer_from(&offer.caller, &offer.action, &offer.args).map_err(|e| e.to_string()))
                    };
                    activate = answer.is_ok() && offer.acts;
                    let _ = offer.reply.send(answer);
                    if !activate {
                        if let Some(p) = &mut probe {
                            p.operated();
                        }
                        return Ok(vm.picture());
                    }
                    (vm, false)
                }
                task => {
                    let vm = self.worker.as_mut().context("The window worker stopped.")?;
                    if matches!(task, Task::CheckAccess | Task::Disconnected) {
                        check(vm)?;
                    }
                    advance(&mut vm.vm, &mut vm.clock, self.options.now(), probe.as_mut())?;
                    // A timer and a key press can both complete before this
                    // frame. Drain each command before sending the next one.
                    sounds[0] = vm.vm.take_tones();
                    if !matches!(task, Task::CheckAccess) {
                        // The grant can expire behind another turn. Check
                        // after advancing time and before sending this edit.
                        if vm.sensitive || matches!(task, Task::Edit { deferred: true, .. } | Task::Edit { secret: true, .. }) {
                            check(vm)?;
                        }
                        sounds[1] = vm.apply(task)?;
                    }
                    (vm, false)
                }
            };
            if let Some(p) = &mut probe {
                p.operated();
            }
            vm.theme(&self.palette);
            let mut view = vm.vm.render(f64::from(w), f64::from(h))?;
            if let Some(p) = &mut probe {
                p.rendered();
            }
            vm.catalog.translate(&mut view, vm.vm.program());
            if self.options.embedded {
                prepare_sample(&mut view.nodes);
            }
            gestures::prepare(&mut view.nodes, true);
            ensure!(view.nodes.iter().any(|node| node.kind != "Title" && node.props.get("away") != Some(&Value::Bool(true))), "This revision produced an empty window.");
            if opening {
                vm.vm.commit_window()?;
            }
            if !vm.sensitive && view.walk().any(|n| n.kind == "Field" && n.props.get("secret") == Some(&Value::Bool(true))) {
                vm.sensitive = true;
                vm.inspector = None;
                if let Some(files) = &vm.files {
                    vm.vm.set_files(Box::new(files.clone().private(true)));
                }
                probe = None;
            }
            vm.shown = Arc::new(view);
            if !switching {
                vm.inspect();
            }
            Ok(vm.picture())
        }));
        let result = match outcome {
            Ok(Ok(picture)) => Ok(picture),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(_) => {
                if candidate.is_none() {
                    self.worker = None;
                }
                Err("The window worker stopped. Your text is still in this window.".into())
            }
        };
        if result.is_err()
            && opening
            && let Some(worker) = candidate.as_mut().or(self.worker.as_mut())
        {
            worker.vm.abort_window();
        }
        if result.is_err()
            && denied.is_none()
            && let Some(vm) = candidate.as_ref().or(self.worker.as_ref())
        {
            denied = Denied::check(self.options.access.as_deref(), &vm.revision);
        }
        if let Some(denial) = &denied {
            // A failed vote can still leave the old app running.
            if candidate.is_none() {
                self.options.forget_denied(self.id, self.first_open, denial);
            }
            // Destroy the child process on its worker. A staged candidate
            // keeps the current window alive until the broker decides.
            if candidate.take().is_none() {
                self.worker = None;
            }
            initial = None;
        }
        if let Some(p) = probe {
            p.finish(result.is_ok());
        }
        Completed { sounds, worker: self.worker, size: self.size, result, candidate, initial, activate, denied }
    }
}

impl Worker {
    pub(crate) fn build(options: &Options, id: u64, opening: Opening, before: Option<String>, stop: &Cancellation, notify: Notify) -> Result<Box<Self>> {
        let build = if matches!(opening, Opening::Window) { &options.build } else { &options.revisions.as_ref().context("No revision source is configured.")?.1 };
        let catalog =
            if let (Some((profile, app)), Some(revision)) = (&options.authoring, &before) { Catalog::load(profile, app, revision, olo_kit::words::current().code)? } else { Catalog::default() };
        let started = (options.timings.is_some() && !options.private && !options.preview).then(crate::timing::monotonic_us);
        let coordinated = matches!(opening, Opening::Coordinated(_));
        let pending = match opening {
            Opening::Coordinated(Some(start)) => start.take(),
            _ => None,
        };
        let used_pending = pending.is_some();
        let mut vm = match build(WindowStart { cancel: stop.stop.clone(), pending }) {
            Ok(vm) => vm,
            Err(error) => {
                if !coordinated
                    && !stop.stop.load(Ordering::Relaxed)
                    && let (Some(revision), Some(done)) = (&before, &options.rendered)
                    && before == options.revision()?
                {
                    done(revision, false);
                }
                return Err(error);
            }
        };
        if let Some(base) = &options.native_base {
            let (registry, app) = options.installation.as_ref().context("This desktop view needs its installed app.")?;
            ensure!(registry.base(app)?.base == *base, "The installed app has changed. Close and reopen it.");
        }
        let build_span = started.map(|at| (at, crate::timing::monotonic_us()));
        ensure!(!stop.stop.load(Ordering::Relaxed), "Opening the window was cancelled.");
        ensure!(before == options.revision()?, "The active revision changed while the window was opening.");
        let assets = Assets::new(options, before.as_deref(), vm.program(), stop.stop.clone());
        let revision = before.unwrap_or_else(|| format!("{:016x}", fingerprint([vm.program().source.as_bytes()])));
        let files = (!options.preview).then(|| {
            let mut files = Choices::new(stop.clone()).for_app(options.app()).private(options.private);
            files.live_clock = options.clock.is_none();
            vm.set_files(Box::new(files.clone()));
            files
        });
        vm.set_cancel(stop.stop.clone());
        let cancelled = stop.stop.clone();
        vm.on_refresh(Arc::new(move || {
            if !cancelled.load(Ordering::Relaxed) {
                notify();
            }
        }));
        let events = Arc::new(vm.program().ons.iter().map(|on| on.event.to_string()).collect());
        let inspector = options.inspection_path(id).map(|path| Inspector { path, app: options.app().to_owned(), id, previous: None, ids: Default::default() });
        Ok(Box::new(Self {
            identity: Arc::new(()),
            vm,
            revision,
            files,
            assets,
            clock: options.now(),
            events,
            inspector,
            catalog,
            build_span,
            coordinated,
            used_pending,
            sensitive: false,
            shown: Arc::default(),
        }))
    }

    pub(crate) fn revision(&self) -> &str {
        &self.revision
    }

    pub(crate) fn stopped(&self) -> bool {
        self.vm.stopped()
    }

    fn used_desktop(&self) -> bool {
        self.files.as_ref().is_some_and(|f| f.used_desktop.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    pub(crate) fn mark_desktop_read(&self) {
        self.files.as_ref().unwrap().used_desktop.store(true, Ordering::Relaxed);
    }

    fn picture(&mut self) -> Picture {
        let state = if self.sensitive { Value::Null } else { self.vm.state() };
        // Never hand the UI file access. Send only the predecoded image
        // requested by a visible Preview in this window's current view.
        let mut previews = std::collections::HashMap::new();
        let transient = self.used_desktop();
        if !self.sensitive && (transient || self.assets.is_some()) {
            let capture = self.files.as_ref().filter(|_| transient);
            crate::assets::collect(&self.shown.nodes, &mut self.assets, capture, &mut previews);
        }
        Picture {
            owner: self.identity.clone(),
            transient,
            previews: Arc::new(previews),
            view: self.shown.clone(),
            sensitive: self.sensitive,
            state: Arc::new(state),
            events: self.events.clone(),
            revision: self.revision.clone(),
            next_wake: self.vm.next_wake(),
        }
    }

    fn start(&mut self, p: &palette::Palette, saved: Option<&Snapshot>, opening: bool) -> Result<()> {
        self.theme(p);
        self.vm.set_clock(self.clock);
        if let Some(saved) = saved {
            self.vm.restore_window(&saved.state).context("Couldn’t restore the previous window")?;
        } else if opening {
            self.vm.open_window()?;
        } else {
            self.vm.open()?;
        }
        Ok(())
    }

    fn theme(&mut self, p: &palette::Palette) {
        let roles = [
            ("text", p.panel_text),
            ("text2", p.control_text),
            ("text3", p.shadow),
            ("accent", p.keyboard_navigation),
            ("on_accent", p.list_selected_item_text),
            ("pane", p.panel_background),
            ("raised", p.control_background),
            ("sunken", p.document_background),
            ("side", p.list_background),
            ("line", p.control_border),
            ("hover", p.control_highlight),
            ("chosen", p.list_selected_background),
            ("good", p.success),
            ("warn", p.warning),
            ("bad", p.failure),
        ];
        let colors = roles.into_iter().map(|(role, rgba)| (role.to_owned(), u32::from_be_bytes(rgba))).collect::<BTreeMap<_, _>>();
        self.vm.set_theme(p.mode == palette::ThemeMode::Dark, colors);
    }

    fn apply(&mut self, task: Task) -> Result<Vec<Tone>> {
        match task {
            Task::Refresh => {}
            Task::Event(event, args) => self.vm.event(event, &args)?,
            Task::Native { host, owner, binding, event } => {
                // A fast scan can finish before the picker has turned into
                // a map. Resolve its listener in the last published view.
                if Arc::ptr_eq(&owner, &self.identity)
                    && binding.upgrade().is_some()
                    && let Some(n) = crate::controls::platform::slot(&self.shown, host)
                    && let Some(callback) = n.callbacks.get("change")
                {
                    self.vm.invoke(*callback, &[Value::String(event)])?;
                }
            }
            Task::Edit { key, kind, secret, text, .. } => {
                let text = text.context("The field changed before its draft could be sent. Check the draft before continuing.")?;
                let current = self.shown.walk().find(|n| n.key == key && n.kind == kind && n.props.get("secret").and_then(Value::as_bool).unwrap_or(false) == secret);
                let callback = current.and_then(|n| n.callbacks.get("change")).context("This field no longer accepts changes.")?;
                self.vm.invoke(*callback, &[Value::String(text)])?;
            }
            Task::Action { key, kind, name, args, guard, owner } => {
                // An order or popup can be meaningful only in the worker
                // that issued it. A replacement VM can reuse its numbers.
                ensure!(owner.is_none_or(|worker| Arc::ptr_eq(&worker, &self.identity)), "This control is no longer available.");
                let target = self.shown.walk().find(|node| node.key == key && node.kind == kind && guard.current(node, &args, &self.shown));
                let callback = target.and_then(|n| n.callbacks.get(name)).context("This control is no longer available.")?;
                self.vm.invoke(*callback, &args)?;
            }
            Task::Visible { key, rows, columns } => self.vm.set_visible(&key, rows, columns),
            Task::Files { paths, dropped } => {
                let files = self.files.as_ref().context("This preview uses simulated files.")?;
                ensure!(self.events.contains("open_file") || (dropped && self.events.contains("drop")), "This app doesn’t open files.");
                let mut opened = Vec::with_capacity(paths.len());
                for path in paths {
                    opened.push(Value::String(files.opened(&path).map_err(|s| anyhow!(s))?));
                }
                if dropped && self.events.contains("drop") {
                    self.vm.event("drop", &[Value::Array(opened)])?;
                } else {
                    let mut batch = Vec::new();
                    for file in opened {
                        self.vm.event("open_file", &[file])?;
                        Tone::merge(&mut batch, &mut self.vm.take_tones());
                    }
                    return Ok(batch);
                }
            }
            Task::Offer(_) | Task::Stage(..) | Task::Open | Task::CheckAccess | Task::Disconnected => unreachable!(),
        }
        Ok(self.vm.take_tones())
    }

    fn inspect(&mut self) {
        if let Some(inspector) = &mut self.inspector {
            inspector.write(&self.shown, &self.vm.program().source, &self.revision);
        }
    }
}

// A delayed wake can cover a whole chain of short waits. Return to the
// input queue at each deadline so a queued Stop can interrupt a search.
fn advance(vm: &mut Runtime, clock: &mut i64, now: i64, probe: Option<&mut crate::timing::Probe>) -> Result<()> {
    let mut times = None;
    if now >= *clock {
        let through = vm.next_wake().unwrap_or(now).clamp(*clock, now);
        let elapsed = through.saturating_sub(*clock);
        let result = if probe.is_some() { vm.advance_timed(elapsed) } else { vm.advance(elapsed).map(|_| None) };
        // A desktop prompt can finish after the original wake, even when
        // the code handling its reply fails.
        *clock = vm.clock();
        times = result?;
    }
    if let Some(p) = probe {
        p.advanced(times);
    }
    Ok(())
}

fn forget_file(path: Option<PathBuf>) {
    if let Some(path) = path
        && let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("Couldn’t remove the revoked window snapshot. {error}");
    }
}

impl Options {
    pub(crate) fn after_disconnect(self: &Arc<Self>, id: u64) -> impl FnOnce() + Send + 'static {
        // The disconnect already removed the control list. Invalidate
        // the old draft now, even if the cleanup runs after a new grant.
        self.protection.after_disconnect(id);
        let options = self.clone();
        move || drop(options.draft_writer(id))
    }

    pub(crate) fn app(&self) -> &str {
        self.authoring.as_ref().map_or(&self.app_id, |(_, id)| id)
    }

    pub(crate) fn now(&self) -> i64 {
        if let Some((millis, since)) = self.clock {
            millis.saturating_add(since.elapsed().as_millis() as i64)
        } else {
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
        }
    }

    pub(crate) fn revision(&self) -> Result<Option<String>> {
        if let Some((registry, id)) = &self.installation {
            return Ok(Some(registry.status(id)?.revision));
        }
        self.authoring.as_ref().map(|(profile, id)| Registry::new(profile).status(id).map(|r| r.revision)).transpose()
    }

    pub(crate) fn inspection_path(&self, id: u64) -> Option<PathBuf> {
        self.inspection.as_ref().filter(|_| !self.private).map(|dir| dir.join(format!("window-{id}.json")))
    }

    pub(crate) fn draft_path(&self, id: u64) -> Option<PathBuf> {
        self.drafts.as_ref().filter(|_| !self.private).map(|dir| dir.join(format!("window-{id}.json")))
    }

    // The first writer after revocation removes the previous draft.
    // A later cleanup must leave any new save in place.
    pub(crate) fn draft_writer(&self, id: u64) -> std::sync::MutexGuard<'_, ()> {
        let guard = self.protection.writing();
        if self.protection.take_removal(id) {
            forget_file(self.draft_path(id));
        }
        guard
    }

    pub(crate) fn forget_denied(&self, id: u64, first_open: bool, denial: &Denied) {
        let erase = self.invalidate_denied(id, first_open, denial);
        self.clear_files(id, erase);
    }

    // An initial refusal or a disconnect leaves the previous draft intact.
    // On a confirmed revocation invalidate pending saves before queuing I/O.
    pub(crate) fn invalidate_denied(&self, id: u64, first_open: bool, denial: &Denied) -> bool {
        let erase = !first_open && denial.confirmed();
        if erase {
            self.protection.revoke(id);
        }
        erase
    }

    pub(crate) fn clear_files(&self, id: u64, erase_draft: bool) {
        let _guard = self.protection.writing();
        self.remove_files(id, erase_draft);
    }

    /// A late denial of a stale snapshot cannot revoke a newer grant or
    /// delete the draft that a newly authorized window just saved.
    pub(crate) fn forget_if_current(&self, id: u64, epoch: u64) {
        let _guard = self.protection.writing();
        if self.protection.revoke_if_current(id, epoch) {
            self.remove_files(id, true);
        }
    }

    fn remove_files(&self, id: u64, erase_draft: bool) {
        if erase_draft {
            forget_file(self.draft_path(id));
        }
        forget_file(self.inspection_path(id));
    }

    /// Clear both public files before the first protected view. Sync the
    /// containing directories so a restart cannot bring either file back.
    pub(crate) fn protect(&self, id: u64) -> std::io::Result<()> {
        let _guard = self.protection.writing();
        let remove = |path: Option<PathBuf>| -> std::io::Result<()> {
            let Some(path) = path else { return Ok(()) };
            match std::fs::remove_file(&path) {
                Ok(()) => std::fs::File::open(path.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?.sync_all(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            }
        };
        remove(self.draft_path(id)).and(remove(self.inspection_path(id)))
    }

    fn read_draft(&self, id: u64) -> Result<Option<Snapshot>> {
        let Some(path) = self.draft_path(id) else { return Ok(None) };
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let saved: Snapshot = serde_json::from_slice(&bytes).context("Couldn’t read the previous draft")?;
        ensure!(saved.version == 1 && saved.app == self.app_id && saved.window == id, "The saved draft belongs to another window or version.");
        Ok(Some(saved))
    }
}

struct Inspector {
    app: String,
    id: u64,
    path: PathBuf,
    previous: Option<Vec<u8>>,
    ids: BTreeMap<(u32, u32), String>,
}

impl Inspector {
    // IDs computed from a record or a field could contain private text.
    // Only IDs spelled out in the definition can enter the source map.
    fn write(&mut self, view: &View, source: &str, revision: &str) {
        let mut seen = BTreeSet::new();
        let controls: Vec<_> = view
            .walk()
            .filter_map(|node| {
                if node.props.get("secret") == Some(&Value::Bool(true)) || node.start >= node.end || !seen.insert((node.start, node.end)) {
                    return None;
                }
                let id = self.ids.entry((node.start, node.end)).or_insert_with(|| {
                    // Take the literal template, including the original names
                    // of its variables. Never interpolate the current record.
                    let expression = source.get(node.start as usize..node.end as usize).unwrap_or_default();
                    source_id(expression).unwrap_or_else(|| format!("at-{}", node.start))
                });
                Some(json!({"id":id,"kind":node.kind,"start":node.start,"end":node.end,"rules":node.rules,"actions":node.callbacks.keys().collect::<Vec<_>>() }))
            })
            .collect();
        let metadata = json!({"version":1,"app":self.app,"window":self.id.to_string(),"revision":revision,"controls":controls});
        if let Ok(bytes) = serde_json::to_vec(&metadata)
            && self.previous.as_ref() != Some(&bytes)
            && store::write_private(&self.path, &bytes).is_ok()
        {
            self.previous = Some(bytes);
        }
    }
}

fn source_id(expression: &str) -> Option<String> {
    use otalk_lang::lex::{Tok, lex};
    let tokens = lex(expression).ok()?;
    let mut depth = 0usize;
    for fields in tokens.windows(3) {
        match &fields[0].tok {
            Tok::Sign("(") => depth += 1,
            Tok::Sign(")") => depth = depth.saturating_sub(1),
            Tok::Sign("{") if depth == 0 => break,
            Tok::Name(name) if depth == 1 && &**name == "id" && fields[1].tok == Tok::Sign(":") && matches!(fields[2].tok, Tok::Text(_)) => {
                let source = fields[2].at.of(expression);
                return Some(source.trim_matches('"').into());
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use otalk_lang::{Inputs, compile};

    #[test]
    fn a_sample_cannot_claim_focus_return_or_secret_input() {
        use otalk_runtime::Node;
        let mut nodes = vec![Node {
            kind: "Column".into(),
            children: vec![
                Node { kind: "Field".into(), props: [("focus".into(), json!(true))].into(), ..Default::default() },
                Node { kind: "Button".into(), props: [("kind".into(), json!("main"))].into(), ..Default::default() },
                Node {
                    kind: "Field".into(),
                    props: [("secret".into(), json!(true)), ("text".into(), json!("private example"))].into(),
                    callbacks: [("change".into(), 1)].into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }];
        prepare_sample(&mut nodes);
        let controls = &nodes[0].children;
        assert!(!controls[0].props.contains_key("focus"));
        assert!(!controls[1].props.contains_key("kind"));
        assert_eq!(controls[2].kind, "Text");
        assert!(controls[2].callbacks.is_empty());
        assert!(!serde_json::to_string(&nodes).unwrap().contains("private example"));
    }

    #[test]
    fn an_abandoned_vote_reaps_the_waiting_child_off_the_looper() -> Result<()> {
        struct Report(mpsc::Sender<std::thread::ThreadId>);
        impl Drop for Report {
            fn drop(&mut self) {
                let _ = self.0.send(std::thread::current().id());
            }
        }
        let (done, reaped) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        tx.send(Report(done)).unwrap();
        drop(Starting(Some(rx)));
        assert_ne!(reaped.recv_timeout(std::time::Duration::from_secs(5))?, std::thread::current().id());
        Ok(())
    }

    #[test]
    fn only_a_ready_worker_is_claimed_for_the_revision() {
        let (tx, rx) = mpsc::channel();
        tx.send(42).unwrap();
        assert_eq!(Starting(Some(rx)).take(), Some(42));
        let (tx, rx) = mpsc::channel();
        assert_eq!(Starting(Some(rx)).take(), None);
        assert_eq!(tx.send(1).unwrap_err().0, 1);
    }

    #[test]
    fn a_late_wake_returns_to_the_input_queue_before_the_next_wait() -> Result<()> {
        let source = r#"app Search {
            state stopped = false
            state matches = 0
            task scan() {
                wait(80ms)
                if stopped { return }
                matches += 1
                wait(1ms)
                if stopped { return }
                matches += 1
            }
            on open { start scan() }
            view { Button("Stop", press: () => stopped = true) }
        }"#;
        let program = compile(Inputs { app: source, ..Default::default() }).map_err(|e| anyhow!(e.show()))?;
        let mut runtime = Runtime::local(otalk_runtime::Runtime::new(Arc::new(program))?);
        let mut clock = 0;
        runtime.open()?;
        advance(&mut runtime, &mut clock, 0, None)?;
        assert_eq!(runtime.next_wake(), Some(80));
        advance(&mut runtime, &mut clock, 300, None)?;
        assert_eq!(runtime.state()["matches"], 1);
        let view = runtime.render(480., 300.)?;
        runtime.invoke(view.nodes[0].callbacks["press"], &[])?;
        advance(&mut runtime, &mut clock, 300, None)?;
        assert_eq!(runtime.state()["matches"], 1);
        assert_eq!(runtime.next_wake(), None);
        Ok(())
    }
}
