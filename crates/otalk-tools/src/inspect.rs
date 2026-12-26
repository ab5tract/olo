//! Resolve durable IDs against one compiler snapshot. Live inspection carries
//! static control metadata only. No window text is needed for source lookup.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use otalk_check::Fixture;
use otalk_lang::{Location, Program, SourceIndex, SourceMap, Span, files};
use otalk_package::{Draft, Effective, Layer, Registry};
use otalk_spec::Spec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::mapping::Catalog;
use crate::reviews::Reviews;
use crate::validation::{Imports, compile, options};

pub(crate) fn map<'a>(app: &str, revision: &str, source: &'a str, ends: usize, effective: &Effective) -> SourceMap<'a> {
    let mut map = SourceMap::new(app, revision, source, ends);
    // The preservation run compiles the candidate's checks alongside the
    // previous app. Only the checks share offsets, relative to their start.
    let old_end = effective.source.len();
    let same_app = source.get(..ends) == Some(effective.source.as_str());
    let same_checks = source.get(ends + 1..) == Some(effective.checks.as_str());
    let projected = |at: Span| {
        if (at.start as usize) > old_end { same_checks.then(|| Span::new(ends + at.start as usize - old_end, ends + at.end as usize - old_end)) } else { same_app.then_some(at) }
    };
    for (at, layer) in effective.origins() {
        if let Some(at) = projected(at) {
            map.set_origin(at, layer);
        }
    }
    for (at, layer, text, original) in effective.editable_origins() {
        if let Some(at) = projected(at) {
            map.set_editable(at, layer, text, original);
        }
    }
    map
}

fn index(app: &str, draft: &Draft, p: &Program, e: &Effective) -> SourceIndex {
    SourceIndex::new(p, &map(app, draft.expected.as_deref().unwrap_or(""), &p.source, p.ends, e))
}

pub(crate) fn schema_of(program: &Program) -> Value {
    let mut kinds = BTreeMap::new();
    for &i in &program.brings {
        let record = &program.types.records[i as usize];
        let fields: BTreeMap<_, _> = record.fields[..record.declared()].iter().map(|f| (f.name.as_ref(), program.types.show(&f.ty))).collect();
        let descriptions: BTreeMap<_, _> = record.fields[..record.declared()].iter().filter_map(|f| f.about.as_deref().map(|text| (f.name.as_ref(), text))).collect();
        let rules: Vec<_> = record.rules.iter().map(|r| r.code.as_ref()).collect();
        kinds.insert(record.name.as_ref(), json!({"fields":fields,"descriptions":descriptions,"rules":rules}));
    }
    let offers: BTreeMap<_, _> = program
        .offers
        .iter()
        .map(|offer| {
            let params: Vec<_> = offer.params.iter().map(|(name, ty)| json!({"name":name.as_ref(),"type":program.types.show(ty)})).collect();
            (offer.name.as_ref(), json!({"params":params,"result":program.types.show(&offer.result),"about":offer.about.as_ref(),"action":offer.acts}))
        })
        .collect();
    let mappings: Vec<_> = program
        .lenses
        .iter()
        .map(|lens| {
            let fields: BTreeMap<_, _> = lens.fields.iter().map(|(name, how)| (name.as_ref(), json!({"reads":how.reads(),"writes":how.writes()}))).collect();
            json!({"from":lens.from.as_ref(),"to":lens.name.as_ref(),"fields":fields,"hidden":lens.hidden})
        })
        .collect();
    json!({"app":program.name.as_ref(),"kinds":kinds,"offers":offers,"mappings":mappings})
}

pub(crate) fn migrations(before: &Program, after: &Program) -> BTreeSet<String> {
    let mut changed = BTreeSet::new();
    let keeps = |p: &Program| {
        p.keeps
            .iter()
            .map(|keep| {
                let global = &p.globals[keep.global as usize];
                (global.name.to_string(), p.types.shape(&global.ty))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let old = keeps(before);
    let new = keeps(after);
    for (name, ty) in old {
        if new.get(&name) != Some(&ty) {
            changed.insert(format!("keep {name}"));
        }
    }
    let old = schema_of(before);
    let new = schema_of(after);
    if let Some(kinds) = old["kinds"].as_object() {
        for (name, kind) in kinds {
            if &new["kinds"][name] != kind {
                changed.insert(format!("kind {name}"));
            }
        }
    }
    changed
}

pub(crate) fn list(registry: &Registry) -> Result<Value> {
    let mut apps = Vec::new();
    for receipt in registry.list()? {
        let mut row = json!({"id":receipt.id,"name":receipt.name,"version":receipt.version,"enabled":receipt.enabled,"revision":receipt.revision});
        if receipt.enabled {
            match registry.edit(&receipt.id).and_then(|d| compile(registry, &d)) {
                Ok(program) => row["schema"] = schema_of(&program),
                Err(e) => row["problem"] = Value::String(e.to_string()),
            }
        }
        apps.push(row);
    }
    Ok(json!({"version":crate::VERSION,"apps":apps,"capabilities":capabilities()}))
}

fn capabilities() -> Value {
    json!([
        "discover",
        "requests",
        "reply",
        "guide",
        "create",
        "read",
        "read_effective",
        "locate",
        "rule",
        "definition",
        "complete",
        "inspect_source",
        "plan_layer",
        "batch",
        "propose_mapping",
        "repair",
        "preview",
        "check",
        "report",
        "apply",
        "discard",
        "undo",
        "redo",
        "cancel",
        "progress"
    ])
}

pub(crate) struct Inspection<'a> {
    pub app: &'a str,
    pub draft: &'a Draft,
    pub program: Arc<Program>,
    pub effective: Effective,
    pub index: SourceIndex,
    pub imports: Imports,
}

impl<'a> Inspection<'a> {
    pub fn new(registry: &Registry, app: &'a str, draft: &'a Draft) -> Result<Self> {
        let imports = Imports::resolve(registry, draft)?;
        let effective = draft.effective()?;
        let program = Arc::new(effective.compile(&imports.interfaces)?);
        let index = index(app, draft, &program, &effective);
        Ok(Self { app, draft, program, effective, index, imports })
    }

    fn reviews(&self, registry: &Registry, catalog: &Catalog) -> Result<Reviews> {
        let mut input = options(&self.effective, &self.imports, registry.observe(self.app)?.as_ref())?;
        input.revision = self.draft.expected.clone().context("The app is not installed.")?;
        input.schemas = catalog.hashes(&self.program);
        Reviews::current(registry, self.app, &otalk_check::Inputs::new(&self.program, &input))
    }

    pub fn discover(&self, registry: &Registry, catalog: &Catalog) -> Result<Value> {
        let draft = self.draft;
        let effective = &self.effective;
        let reviews = self.reviews(registry, catalog)?;
        let layers: Vec<_> = draft.layers.iter().map(Layer::info).collect();
        let fixture = Fixture { settings: effective.settings.clone(), ..Default::default() };
        let settings = otalk_check::settings(self.program.clone(), &fixture, &self.imports.programs)?;
        let files: Vec<_> = draft.base.files.keys().collect();
        let spec = Spec::read(&effective.spec);
        let rules: BTreeMap<_, _> = spec.lines().map(|l| (&l.id, l.words())).collect();
        let access: Vec<_> = self
            .program
            .needs
            .iter()
            .map(|n| json!({"operation":n.access.to_string(),"because":n.because.as_ref(),"fields":n.fields.as_ref().map(|fields|fields.iter().map(|s|s.as_ref()).collect::<Vec<_>>())}))
            .collect();
        let dependencies: BTreeMap<_, _> = self.imports.programs.iter().map(|program| (program.name.as_ref(), schema_of(program))).collect();
        Ok(json!({
            "version":crate::VERSION,"capabilities":capabilities(),"manifest":draft.base.manifest,
            "rules":self.index.rules,"text":rules,"definitions":self.index.definitions,
            "checks":self.index.checks,"settings":settings,"layers":layers,"disabled":draft.disabled,
            "dependencies":draft.base.manifest.dependencies,"files":files,"access":access,
            "history":registry.history(self.app)?,"reviews":{"replay":reviews.replay,"reports":reviews.reports},"schema":schema_of(&self.program),"imported_schemas":dependencies,
            "diagnostics":self.index.validate(&effective.spec),
        }))
    }

    pub fn rule(&self, registry: &Registry, catalog: &Catalog, id: &str) -> Result<Value> {
        let reviews = self.reviews(registry, catalog)?;
        let reports: Vec<_> = reviews.reports.iter().filter(|r| r.rule == id).collect();
        let rule = self.index.rules.get(id).context("There is no rule with that ID.")?;
        let spec = Spec::read(&self.effective.spec);
        let text = spec.line(id).map(|line| line.words());
        let checks: Vec<_> = rule.checks.iter().map(|&i| &self.index.checks[i]).collect();
        let example = rule.checks.iter().map(|&i| self.program.checks[i].at.of(&self.program.source)).min_by_key(|c| c.len());
        Ok(json!({"rule":id,"text":text,"definitions":rule.definitions,"checks":checks,"accesses":rule.accesses,"example":example,"replay":reviews.replay.get(id),"reports":reports}))
    }

    pub fn definition(&self, registry: &Registry, id: &str) -> Result<Value> {
        let definition = self.index.definition(id).context("There is no definition with that ID.")?;
        let base = registry.base(self.app)?;
        let published = base.effective()?;
        let original = published.compile(&self.imports.interfaces)?;
        let shipped = index(self.app, &base, &original, &published);
        let rules: Vec<_> = self.index.rules.iter().filter_map(|(key, rule)| rule.definitions.iter().any(|name| name == id).then_some(key)).collect();
        let mut seen = BTreeSet::new();
        let mut pending = definition.dependencies.clone();
        while let Some(id) = pending.pop() {
            if seen.insert(id.clone())
                && let Some(d) = self.index.definition(&id)
            {
                pending.extend(d.dependencies.iter().cloned());
            }
        }
        Ok(json!({
            "definition":definition,"rules":rules,"dependencies":seen,
            "effective":snippet(&self.effective,&definition.at),
            "shipped":shipped.definition(id).and_then(|d|snippet(&published,&d.at)),
            "history":self.effective.history.get(id)
        }))
    }

    pub fn inspect_source(&self, path: &str, byte: usize, prefix: &str) -> Result<Value> {
        let text = source_text(&self.effective, path).context("Choose a module or an enabled layer in this revision.")?;
        ensure!(text.is_char_boundary(byte), "Choose a byte offset at a character boundary in {path}.");
        Ok(json!({
            "path":path,"byte":byte,"type":self.index.type_at(path, byte),
            "definition":self.index.definition_at(path,byte),
            "completions":self.index.complete_at(path,byte,prefix)
        }))
    }

    pub fn locate(&self, root: &Path, window: Option<&str>, id: &str) -> Result<Value> {
        let revision = self.draft.expected.as_deref().context("The app is not installed.")?;
        let map = map(self.app, revision, &self.program.source, self.program.ends, &self.effective);
        let control = if let Some(window) = window {
            let n = window.parse::<u64>().context("Choose a numbered window.")?;
            let dir = root.join(self.app).join("windows");
            ensure!(dir.symlink_metadata()?.is_dir(), "Window inspection is unavailable.");
            let path = dir.join(format!("window-{n}.json"));
            let snapshot: Window = serde_json::from_slice(&crate::client::read(&path)?)?;
            ensure!(snapshot.version == 1 && snapshot.app == self.app && snapshot.window == window && snapshot.revision == revision, "This window does not show the requested revision.");
            snapshot.controls.into_iter().find(|node| node.id == id)
        } else {
            let fixture = Fixture { settings: self.effective.settings.clone(), ..Default::default() };
            let preview = otalk_check::preview_with(self.program.clone(), &fixture, &[], &self.imports.programs, Default::default())?;
            preview.view.walk().find(|node| node.key == id).map(|node| Control {
                id: node.key.clone(),
                kind: node.kind.clone(),
                start: node.start,
                end: node.end,
                rules: node.rules.clone(),
                actions: node.callbacks.keys().cloned().collect(),
            })
        }
        .context("This control is unavailable in the selected window.")?;
        let at = map.locate(Span { start: control.start, end: control.end });
        // An inserted control and its containing view can belong to two
        // different source files. Match the original compiled spans first.
        let definition =
            self.program.declarations.iter().filter(|d| d.at.start <= control.start && d.at.end >= control.end).min_by_key(|d| d.at.end - d.at.start).and_then(|d| self.index.definition(&d.id));
        Ok(json!({"id":id,"kind":control.kind,"at":at,"rules":control.rules,"actions":control.actions,"definition":definition}))
    }
}

#[derive(Deserialize)]
struct Window {
    version: u32,
    app: String,
    window: String,
    revision: String,
    controls: Vec<Control>,
}

#[derive(Deserialize)]
struct Control {
    id: String,
    kind: String,
    start: u32,
    end: u32,
    rules: Vec<String>,
    actions: Vec<String>,
}

fn snippet<'a>(effective: &'a Effective, at: &Location) -> Option<&'a str> {
    source_text(effective, &at.file)?.get(at.start.byte..at.end.byte)
}

pub(crate) fn source_text<'a>(effective: &'a Effective, path: &str) -> Option<&'a str> {
    if let Some(layer) = path.strip_prefix("layers/").and_then(|s| s.strip_suffix(".otalk")) {
        return effective.layer_source(layer);
    }
    let (joined, main) = if files::is_checks(path) { (&effective.checks, files::CHECKS) } else { (&effective.source, files::APP) };
    files::get(joined, main, path)
}
