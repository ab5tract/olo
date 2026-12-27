//! Exercise the readable packages that ship in the executable, their rule
//! indexes, and every check under the same sandbox used for a personal edit.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use otalk_check::{Options, Runner, Status};
use otalk_examples::{DEMOS, demo, embedded, hours_release, layers, samples};
use otalk_lang::{Compiler, Inputs, Program, SourceIndex, SourceMap};
use otalk_package::{Layer, Package};

fn verify(package: &Package, layers: &[Layer], options: &Options) -> Result<Arc<Program>> {
    let effective = package.effective(layers)?;
    let others: Vec<_> = options.dependencies.iter().map(|p| p.interface()).collect();
    let p = Arc::new(effective.compile(&others).with_context(|| format!("Compiling {} with {:?}", package.manifest.name, effective.order))?);
    let map = SourceMap::new(&package.manifest.id, "test", &p.source, p.ends);
    let index = SourceIndex::new(&p, &map);
    let diagnostics = index.validate(&effective.spec);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    for line in otalk_spec::Spec::read(&effective.spec).lines() {
        assert!(!index.rules[&line.id].checks.is_empty(), "No check for {}", line.id);
    }
    let report = Runner::default().run(p.clone(), options);
    let failures = report.evidence.iter().filter(|e| e.status != Status::Passed).collect::<Vec<_>>();
    assert!(report.passed(), "{} {:?} {failures:#?}", p.name, report.issue);
    assert_eq!(report.evidence.len(), p.checks.len());
    Ok(p)
}

#[test]
fn packed_apps_match_the_editable_sources() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/otalk/apps");
    let temp = tempfile::tempdir()?;
    for package in samples()? {
        let id = &package.manifest.id;
        let disk = Package::open(root.join(id))?;
        assert_eq!(disk, package);
        let catalog = |locale: &str| serde_json::from_slice::<std::collections::BTreeMap<String, String>>(&disk.files[&format!("catalogs/{locale}.json")]);
        let en = catalog("en")?;
        let de = catalog("de")?;
        assert!(!en.is_empty() && en.keys().eq(de.keys()), "Check the English and German catalogs for {id}.");
        assert!(de.values().all(|s| !s.trim().is_empty() && !s.contains(char::is_control)));
        let path = temp.path().join(id);
        package.pack(&path)?;
        assert_eq!(Package::open(&path)?, disk);
    }
    Ok(())
}

#[test]
fn standalone_demos_run_without_dependencies_or_requests() -> Result<()> {
    assert_eq!(embedded()?.iter().map(|p| p.manifest.id.as_str()).collect::<Vec<_>>(), ["hours", "billing", "notebook"]);
    for &id in DEMOS {
        let package = demo(id)?;
        let program = verify(&package, &[], &Options::default())?;
        assert!(program.needs.is_empty() && program.dependencies.is_empty() && program.offers.is_empty(), "{id}");
        assert!(!program.checks.is_empty(), "{id}");
        let mut runtime = otalk_runtime::Runtime::new(program)?;
        runtime.open()?;
        // Run any startup tasks on the isolated host with no desktop adapter.
        runtime.advance(0)?;
        let view = runtime.render(720., 560.)?;
        assert!(view.walk().count() > 1 || view.nodes.first().is_some_and(|n| matches!(n.kind.as_str(), "FolderView" | "ActivityBrowser")), "{id}");
    }
    Ok(())
}

#[test]
fn a_game_layer_adds_art_levels_and_movement_without_host_changes() -> Result<()> {
    let sam = demo("sam")?;
    let guide = include_str!("../../otalk-lang/src/guide/games.md");
    let sandbar = guide.split_once("```otalk-layer\n").unwrap().1.split_once("```").unwrap().0;
    for (name, source) in otalk_examples::demo_layers().into_iter().chain([("sandbar", sandbar)]) {
        let layer = Layer::parse(source)?;
        let base = verify(&sam, &[], &Options::default())?;
        let layered = verify(&sam, &[layer], &Options::default())?;
        assert_eq!(layered.checks.len(), base.checks.len() + 1, "{name}");
    }
    Ok(())
}

#[test]
fn hours() -> Result<()> {
    verify(&hours_release(3)?, &[], &Options::default())?;
    Ok(())
}

#[test]
fn grouping_works_by_day_and_by_project() -> Result<()> {
    let package = hours_release(3)?;
    let (_, source) = layers().into_iter().find(|(id, _)| *id == "weekly-totals").unwrap();
    let layer = Layer::parse(source)?;
    let clean = verify(&package, std::slice::from_ref(&layer), &Options::default())?;
    let mut compiler = Compiler::default();
    let mut compile = |layers: &[Layer]| -> Result<Program> {
        let e = package.effective(layers)?;
        compiler.compile(Inputs { app: &e.source, checks: &e.checks, ..Default::default() }).map_err(|failure| anyhow::anyhow!(failure.show()))
    };
    let before = compile(&[])?;
    let edited = compile(std::slice::from_ref(&layer))?;
    assert!(compiler.stats.reused_files.iter().any(|name| name == "entry.otalk"));
    assert_eq!(edited.funcs, clean.funcs);
    assert_eq!(edited.tables, clean.tables);
    assert_eq!(edited.facts, clean.facts);
    let index = |p: &Program| SourceIndex::new(p, &SourceMap::new("hours", "test", &p.source, p.ends));
    assert!(!index(&before).rules.contains_key("hours.week.totals"));
    assert!(!index(&edited).rules["hours.week.totals"].checks.is_empty());
    verify(&package, &[layer], &Options { settings: [("grouping".into(), "Day".into())].into(), ..Default::default() })?;
    Ok(())
}

#[test]
fn billing() -> Result<()> {
    let package = embedded()?.into_iter().find(|p| p.manifest.id == "billing").unwrap();
    let hours = Arc::new(hours_release(3)?.effective(&[])?.compile(&[])?);
    verify(&package, &[], &Options { dependencies: vec![hours], ..Default::default() })?;
    Ok(())
}

#[test]
fn notebook() -> Result<()> {
    let package = embedded()?.into_iter().find(|p| p.manifest.id == "notebook").unwrap();
    verify(&package, &[], &Options::default())?;
    let (_, source) = layers().into_iter().find(|(id, _)| *id == "section-counts").unwrap();
    verify(&package, &[Layer::parse(source)?], &Options::default())?;
    Ok(())
}
