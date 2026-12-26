use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, atomic::Ordering, mpsc};

use anyhow::{Context, Result, bail, ensure};
use olo_files::file::{open_regular, read_bounded};
use otalk_check::{Fixture, Step, StopFlag, preview_with};
use otalk_package::{Draft, Receipt, Registry};
use serde_json::{Value, json};

use crate::{
    Event, Operation, Request, Response, VERSION,
    changes::{self, Changes},
    inspect::{self, Inspection},
    mapping::{self, Catalog},
    reviews::Reviews,
    trial::Trial,
    validation::{self, Imports},
};

const MAX_REQUEST: usize = 4 * 1024 * 1024;
pub(crate) const MAX_REPLY: u64 = 32 * 1024 * 1024;

pub(crate) fn read(path: &Path) -> Result<Vec<u8>> {
    ensure!(path.symlink_metadata()?.is_file(), "Use a regular file.");
    Ok(read_bounded(open_regular(path)?, MAX_REPLY)?)
}

pub(crate) fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("Choose an authoring directory.")?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

pub(crate) fn private(path: &Path) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => File::open(path.parent().context("Choose a private directory.")?)?.sync_all()?,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(err) => return Err(err.into()),
    }
    ensure!(path.symlink_metadata()?.is_dir(), "Choose a real directory for authoring.");
    Ok(())
}

#[derive(Default)]
struct Activity {
    pending: BTreeMap<String, (String, StopFlag, Event)>,
    subscribers: Vec<mpsc::SyncSender<Event>>,
}

/// Clones share cancellation and events. One-shot clients in the same profile
/// also share saved drafts and receipts for completed write requests.
#[derive(Clone)]
pub struct Client {
    root: PathBuf,
    registry: Registry,
    activity: Arc<Mutex<Activity>>,
    catalog: Arc<Catalog>,
}

impl Client {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self { root: root.as_ref().to_owned(), registry: Registry::new(root), activity: Default::default(), catalog: Default::default() }
    }

    /// Accept the host's static type descriptions or a projection's
    /// approved subset. No account, grant or record handle is required.
    pub fn with_provider_schemas(mut self, schemas: impl serde::Serialize) -> Result<Self> {
        self.catalog = Arc::new(Catalog::new(schemas)?);
        Ok(self)
    }

    /// A slow observer can miss intermediate events. Request progress for
    /// the current rule or use the final response for complete evidence.
    pub fn subscribe(&self) -> mpsc::Receiver<Event> {
        let (sender, receiver) = mpsc::sync_channel(128);
        self.activity.lock().unwrap().subscribers.push(sender);
        receiver
    }

    fn notify(&self, event: Event) {
        let mut active = self.activity.lock().unwrap();
        if let Some((_, _, latest)) = active.pending.get_mut(&event.request) {
            *latest = event.clone();
        }
        active.subscribers.retain(|tx| !matches!(tx.try_send(event.clone()), Err(mpsc::TrySendError::Disconnected(_))));
    }

    fn folder(&self, name: &str) -> Result<PathBuf> {
        fs::create_dir_all(&self.root)?;
        let dir = self.root.join(".authoring");
        private(&dir)?;
        let path = dir.join(name);
        private(&path)?;
        Ok(path)
    }

    fn path(&self, app: &str, id: &str) -> Result<PathBuf> {
        self.registry.active_path(app)?;
        ensure!(id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'), "Choose a valid draft ID.");
        Ok(self.folder("edits")?.join(format!("{app}-{id}.json")))
    }

    fn changes(&self, app: &str, id: &str) -> Result<Changes> {
        let file = self.path(app, id)?;
        let bytes = read(&file).context("This draft is unavailable.")?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn saved(&self, live: &Draft, id: &str, changes: &Changes) -> Result<Draft> {
        let mut proposed = changes.apply(live.clone())?;
        proposed.id = id.into();
        let saved = self.registry.load(&live.base.manifest.id, id)?;
        ensure!(proposed == saved, "The saved draft changed. Review a new draft before applying it.");
        Ok(saved)
    }

    /// Recheck a saved answer on a worker without writing a new draft.
    pub fn describe_draft(&self, app: &str, draft: &str, base: &str) -> Result<Value> {
        let live = self.registry.edit(app)?;
        ensure!(live.expected.as_deref() == Some(base), "The app changed. Read its current revision.");
        let trial = Trial { id: draft, registry: &self.registry, cancel: StopFlag::default(), notify: &|_| {}, catalog: &self.catalog };
        let (_, checked) = self.inspect_saved(&live, draft, &trial)?;
        let mut result = checked.result;
        ensure!(self.registry.status(app)?.revision == base, "The app changed during the check. Read its current revision.");
        result["draft"] = json!(draft);
        Ok(result)
    }

    fn inspect_saved(&self, live: &Draft, draft: &str, trial: &Trial<'_>) -> Result<(Draft, crate::trial::ResultSet)> {
        let app = &live.base.manifest.id;
        let changes = self.changes(app, draft)?;
        let candidate = self.saved(live, draft, &changes)?;
        let checked = trial.evaluate(live, &candidate, &candidate.effective()?, &changes.expect, self.registry.observe(app)?.as_ref())?;
        Ok((candidate, checked))
    }

    /// The returned string is one complete JSON object, even for a malformed request.
    pub fn json(&self, line: &str) -> String {
        let response = if line.len() > MAX_REQUEST {
            Response::empty(String::new()).fail("too_large", "A request can contain up to 4 MiB.")
        } else {
            match serde_json::from_str::<Request>(line) {
                Ok(request) => self.request(request),
                Err(error) => {
                    let header = serde_json::from_str::<Value>(line).unwrap_or_default();
                    let id = header["id"].as_str().unwrap_or_default().to_owned();
                    if header["version"].as_u64().is_some_and(|v| v != u64::from(VERSION)) {
                        unsupported(id)
                    } else {
                        Response::empty(id).fail("invalid_request", format!("Cannot read the request. {error}"))
                    }
                }
            }
        };
        serde_json::to_string(&response).expect("JSON response")
    }

    pub fn request(&self, request: Request) -> Response {
        let id = request.id.clone();
        let empty = Response::empty(id.clone());
        if request.version != VERSION {
            return unsupported(id);
        }
        if id.is_empty() || id.len() > 128 || id.contains(char::is_control) {
            return empty.fail("invalid_request", "Use a request ID of 1 to 128 bytes without control characters.");
        }
        let token = StopFlag::default();
        let began = Event { request: id.clone(), phase: "started".into(), rule: None, done: 0, total: 0 };
        {
            let mut active = self.activity.lock().unwrap();
            if active.pending.contains_key(&id) {
                return empty.fail("busy", "That request is already running.");
            }
            active.pending.insert(id.clone(), (request.app.clone(), token.clone(), began.clone()));
        }
        self.notify(began);
        let response = self.once(&request, token).unwrap_or_else(|e| empty.fail("storage", e.to_string()));
        self.notify(Event { request: id.clone(), phase: if response.ok { "finished" } else { "failed" }.into(), rule: None, done: 1, total: 1 });
        self.activity.lock().unwrap().pending.remove(&id);
        response
    }

    fn once(&self, req: &Request, token: StopFlag) -> Result<Response> {
        if !req.operation.writes() {
            return Ok(self.dispatch(req, token, &|_| Ok(())));
        }
        let payload = serde_json::to_vec(req)?;
        if payload.len() > MAX_REQUEST {
            return Ok(Response::empty(req.id.clone()).fail("too_large", "A request can contain up to 4 MiB."));
        }
        crate::journal::once(&self.registry, &self.folder("requests")?, req, &payload, |reserve| self.dispatch(req, token, reserve))
    }

    fn dispatch(&self, req: &Request, token: StopFlag, reserve: &dyn Fn(&Receipt) -> Result<()>) -> Response {
        let mut response = Response::empty(req.id.clone());
        let notify = |event| self.notify(event);
        let trial = Trial { id: &req.id, registry: &self.registry, cancel: token.clone(), notify: &notify, catalog: &self.catalog };
        let app = &req.app;
        let mut code = "invalid_request";
        let result = (|| -> Result<Value> {
            match &req.operation {
                Operation::Guide { topic } => return Ok(json!({"topic":topic,"text":crate::guide(topic)})),
                Operation::Discover if app.is_empty() => return Ok(self.catalog.describe(inspect::list(&self.registry)?)),
                Operation::Cancel { request } | Operation::Progress { request } => {
                    let active = self.activity.lock().unwrap();
                    let (_, cancel, latest) = active.pending.get(request).filter(|(owner, _, _)| owner == app && request != &req.id).context("That request is not running.")?;
                    if matches!(req.operation, Operation::Cancel { .. }) {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    return Ok(json!({"event":latest,"cancelled":cancel.load(Ordering::Relaxed)}));
                }
                Operation::Create { name, publisher } => {
                    ensure!(app.is_empty() && req.base.is_none(), "A new app receives its own ID.");
                    let draft = self.registry.propose(crate::create(name, publisher)?)?;
                    trial.running()?;
                    let receipt = validation::activate_new(&self.registry, &draft, reserve)?;
                    return receipt_json(&mut response, receipt);
                }
                _ => {}
            }
            let live = self.registry.edit(app)?;
            response.revision = live.expected.clone();
            if (req.operation.writes()
                || req.base.is_some()
                || matches!(req.operation, Operation::Preview { draft: Some(_), .. } | Operation::PlanLayer { .. } | Operation::ReadEffective { .. } | Operation::InspectSource { .. }))
                && req.base != live.expected
            {
                code = "conflict";
                bail!("Send the current revision in base. Read it again if the app has changed.");
            }
            match &req.operation {
                Operation::Requests => crate::requests::pending(&self.registry, app),
                Operation::Reply { request, draft } => {
                    let base = req.base.as_deref().context("Send the active revision in base.")?;
                    code = "rejected";
                    let (candidate, checked) = self.inspect_saved(&live, draft, &trial)?;
                    ensure!(checked.verified.is_some(), "This draft did not pass the requested checks. Repair it before replying.");
                    trial.running()?;
                    crate::requests::reply_checked(&self.registry, app, base, request, &candidate, &trial.cancel)
                }
                Operation::Read { path, draft } => {
                    let text = if let Some(id) = draft {
                        let changes = self.changes(app, id)?;
                        let saved = self.registry.revision(app, &changes.base)?;
                        changes.read(&saved, path)?
                    } else {
                        changes::read(&live, path)?
                    };
                    Ok(json!({"path":path,"text":text}))
                }
                Operation::PlanLayer { edit } => Ok(serde_json::to_value(live.plan(&changes::layer_action(edit)?)?)?),
                Operation::ReadEffective { path } => {
                    let effective = live.effective()?;
                    let text = inspect::source_text(&effective, path).context("Choose a module or an enabled layer in this revision.")?;
                    Ok(json!({"path":path,"text":text}))
                }
                Operation::Batch { edits, expect } => {
                    let mut changes = Changes { base: live.expected.clone().context("Install the app first.")?, expect: expect.clone(), ..Default::default() };
                    changes.extend(&live, edits)?;
                    self.batch(&live, &changes, &trial)
                }
                Operation::ProposeMapping { lens } => {
                    let (changes, details) = mapping::propose(&live, lens)?;
                    let mut result = self.batch(&live, &changes, &trial)?;
                    result["mapping"] = details;
                    Ok(result)
                }
                Operation::Repair { draft, edits, expect } => {
                    let mut changes = self.changes(app, draft)?;
                    if Some(&changes.base) != live.expected.as_ref() {
                        code = "conflict";
                        bail!("This draft belongs to an older revision.");
                    }
                    if let Some(expect) = expect {
                        changes.expect.clone_from(expect);
                    }
                    changes.extend(&live, edits)?;
                    self.batch(&live, &changes, &trial)
                }
                Operation::Preview { draft, fixture, steps } => {
                    let proposed = if let Some(id) = draft {
                        let changes = self.changes(app, id)?;
                        if Some(&changes.base) != live.expected.as_ref() {
                            code = "conflict";
                            bail!("This draft belongs to an older revision.");
                        }
                        Some(changes.apply(live.clone())?)
                    } else {
                        None
                    };
                    self.preview(&live, proposed.as_ref(), fixture, steps, token.clone())
                }
                Operation::Discard { draft } => {
                    let path = self.path(app, draft)?;
                    self.changes(app, draft)?;
                    if self.registry.history(app)?.iter().any(|e| &e.draft == draft) {
                        self.registry.discard(app, draft)?;
                    }
                    fs::remove_file(path)?;
                    Ok(json!({"discarded":draft}))
                }
                Operation::Apply { draft } => {
                    let changes = self.changes(app, draft)?;
                    if Some(&changes.base) != live.expected.as_ref() {
                        code = "conflict";
                        bail!("This draft belongs to an older revision.");
                    }
                    code = "rejected";
                    let candidate = self.saved(&live, draft, &changes)?;
                    let receipt = validation::activate_checked(&self.registry, &candidate, "authoring apply", reserve, |effective, observed| {
                        trial.approved(&live, &candidate, effective, &changes.expect, observed)
                    })?;
                    receipt_json(&mut response, receipt)
                }
                Operation::Undo | Operation::Redo => {
                    let redo = matches!(req.operation, Operation::Redo);
                    if redo {
                        ensure!(self.registry.history(app)?.iter().any(|e| e.revision == live.expected && e.actor == "authoring undo"), "There is no undone edit to redo.");
                    }
                    let draft = self.registry.rollback(app)?;
                    ensure!(draft.expected == live.expected, "The revision changed. Try again.");
                    let actor = if redo { "authoring redo" } else { "authoring undo" };
                    let old = Inspection::new(&self.registry, app, &live)?;
                    code = "rejected";
                    let receipt = validation::activate_checked(&self.registry, &draft, actor, reserve, |effective, observed| {
                        let imports = Imports::resolve(&self.registry, &draft)?;
                        let program = Arc::new(effective.compile(&imports.interfaces)?);
                        ensure!(
                            validation::new_access(&old.program, &old.effective, &program, effective).is_empty(),
                            "This revision needs additional access. Ask the person who owns the profile to review it."
                        );
                        let report = trial.checks(program.clone(), validation::options(effective, &imports, observed)?, "checking");
                        validation::require_pass(&report)?;
                        trial.running()?;
                        Ok((program, report.inputs))
                    })?;
                    receipt_json(&mut response, receipt)
                }
                _ => {
                    let view = Inspection::new(&self.registry, app, &live)?;
                    match &req.operation {
                        Operation::Discover => Ok(self.catalog.describe(view.discover(&self.registry, &self.catalog)?)),
                        Operation::Locate { control } => view.locate(&self.root, req.window.as_deref(), control),
                        Operation::Rule { rule } => view.rule(&self.registry, &self.catalog, rule),
                        Operation::Definition { definition } => view.definition(&self.registry, definition),
                        Operation::Complete { prefix } => Ok(json!({"names":view.index.complete(prefix),"operations":otalk_lang::guide::operations(prefix)})),
                        Operation::InspectSource { path, byte, prefix } => view.inspect_source(path, *byte, prefix),
                        Operation::Report { rule, kind, note } => {
                            ensure!(view.index.rules.contains_key(rule), "This rule does not exist.");
                            let revision = live.expected.as_deref().context("No active revision.")?;
                            Reviews::record(&self.registry, app, revision, *kind, rule, note)?;
                            Ok(json!({"recorded":rule}))
                        }
                        Operation::Check { rules } => {
                            code = "rejected";
                            validation::require_spec(&view.index, &view.effective.spec)?;
                            let mut opts = validation::options(&view.effective, &view.imports, self.registry.observe(app)?.as_ref())?;
                            opts.rules = rules.clone();
                            opts.rerun = true;
                            opts.revision = live.expected.clone().unwrap_or_default();
                            let report = trial.checks(view.program, opts, "checking");
                            let _ = Reviews::rerun(&self.registry, app, &report);
                            Ok(json!({"passed":report.passed(),"report":report}))
                        }
                        _ => unreachable!("handled above"),
                    }
                }
            }
        })();
        match result {
            Ok(result)
                if token.load(Ordering::Relaxed)
                    && matches!(req.operation, Operation::Batch { .. } | Operation::ProposeMapping { .. } | Operation::Repair { .. } | Operation::Check { .. } | Operation::Preview { .. }) =>
            {
                response.result = result;
                response.fail("cancelled", "The request was cancelled.")
            }
            Ok(result) => {
                response.ok = true;
                response.result = result;
                response
            }
            Err(error) => {
                if token.load(Ordering::Relaxed) {
                    code = "cancelled";
                } else if req.base.is_some()
                    && let Ok(status) = self.registry.status(app)
                    && Some(&status.revision) != req.base.as_ref()
                {
                    code = "conflict";
                    response.revision = Some(status.revision);
                }
                response.fail(code, error.to_string())
            }
        }
    }

    fn batch(&self, live: &Draft, changes: &Changes, trial: &Trial<'_>) -> Result<Value> {
        let id = &live.id;
        let bytes = serde_json::to_vec(changes)?;
        ensure!(bytes.len() <= MAX_REQUEST, "The draft exceeds 4 MiB.");
        save(&self.path(&live.base.manifest.id, id)?, &bytes)?;
        let diagnostic = |e: anyhow::Error| json!({"valid":false,"diagnostics":[{"severity":"error","message":e.to_string()}]});
        let evaluated = (|| -> Result<Value> {
            let draft = changes.apply(live.clone())?;
            self.registry.save(&draft, "authoring")?;
            let checked = draft.effective().and_then(|effective| trial.evaluate(live, &draft, &effective, &changes.expect, self.registry.observe(&live.base.manifest.id)?.as_ref()));
            let mut result = checked.map(|trial| trial.result).unwrap_or_else(diagnostic);
            if result.get("summary").is_none() {
                result["summary"]["layers_plan"] = json!(live.layer_summary(&draft));
            }
            Ok(result)
        })();
        let mut result = evaluated.unwrap_or_else(diagnostic);
        result["draft"] = json!(id);
        Ok(result)
    }

    fn preview(&self, live: &Draft, proposed: Option<&Draft>, fixture: &Fixture, steps: &[Step], cancel: StopFlag) -> Result<Value> {
        let render = |draft: &Draft| -> Result<_> {
            let mut inputs = fixture.clone();
            let (program, dependencies) = validation::prepare_preview(&self.registry, draft, &mut inputs)?;
            preview_with(program, &inputs, steps, &dependencies, cancel.clone())
        };
        let before = render(live)?;
        let after = proposed.map(render).transpose()?;
        Ok(json!({"before":before,"after":after}))
    }
}

fn unsupported(id: String) -> Response {
    Response::empty(id).fail("unsupported_version", format!("This host supports otalk editing protocol {VERSION}."))
}

fn receipt_json(response: &mut Response, receipt: Receipt) -> Result<Value> {
    response.revision = Some(receipt.revision.clone());
    Ok(serde_json::to_value(receipt)?)
}
