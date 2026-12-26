//! Concurrent editors, private layer identity and package exports.

use anyhow::Result;
use otalk_package::{Choice, Effective, Layer, Package, Proof, Registry};
use std::{collections::BTreeMap, fs, path::Path};

fn app() -> Result<Package> {
    Package::create("counter", "Counter", "workshop")
}

fn checked(source: &Effective) -> Result<Proof> {
    Ok(Proof::new(&source.compile(&[])?))
}

fn layer(extra: &str, body: &str) -> Result<Layer> {
    Layer::parse(&format!(
        r#"// @layer {{"app":"counter","id":"count","name":"Presses","version":1,"origin":"local","host":[1,1],"base":[1,2]{extra}}}
{body}
"#
    ))
}

#[test]
fn exports_leave_an_existing_document_untouched() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("notes");
    fs::write(&path, "unfinished")?;
    assert!(app()?.pack(&path).is_err());
    assert!(layer("", "// @before buttons\nText(\"Press\")")?.pack(&path).is_err());
    assert_eq!(fs::read_to_string(path)?, "unfinished");
    Ok(())
}

#[test]
fn editors_cannot_overwrite_a_saved_change_or_revive_a_discarded_copy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let reg = Registry::new(dir.path());
    let mut first = reg.propose(app()?)?;
    reg.save(&first, "rae")?;
    let mut stale = reg.load("counter", &first.id)?;
    first.base.manifest.name = "New name".into();
    reg.save(&first, "rae")?;
    stale.base.manifest.name = "Old name".into();
    assert!(reg.save(&stale, "sam").is_err());
    assert!(reg.prepare(&stale, "sam", checked).is_err());
    assert_eq!(reg.load("counter", &first.id)?.base.manifest.name, "New name");
    reg.discard("counter", &first.id)?;
    assert!(reg.save(&stale, "sam").is_err());
    Ok(())
}

#[test]
fn a_disabled_layer_edit_changes_the_saved_stamp_only_after_saving() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let reg = Registry::new(dir.path());
    let mut draft = reg.propose(app()?)?;
    draft.put(layer("", "// @before buttons\nText(\"First\")")?)?;
    draft.toggle("count", false)?;
    assert!(draft.saved_stamp().is_empty());
    reg.save(&draft, "rae")?;
    let previous = reg.load("counter", &draft.id)?;
    assert!(!previous.saved_stamp().is_empty());
    draft.put(layer("", "// @before buttons\nText(\"Second\")")?)?;
    assert_eq!(previous.effective()?.source, draft.effective()?.source);
    assert_eq!(draft.saved_stamp(), previous.saved_stamp());
    reg.save(&draft, "rae")?;
    assert_ne!(draft.saved_stamp(), previous.saved_stamp());
    assert_eq!(draft.saved_stamp(), reg.load("counter", &draft.id)?.saved_stamp());
    Ok(())
}

#[test]
fn standalone_checkers_supply_their_own_inputs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let reg = Registry::new(dir.path());
    let draft = reg.propose(app()?)?;
    assert_eq!(reg.observe("counter")?, None);
    let candidate = reg.prepare_with_inputs(&draft, "rae", |effective, inputs| {
        assert_eq!(inputs, None);
        let mut proof = checked(effective)?;
        proof.inputs.records = "version 1".into();
        Ok(proof)
    })?;
    assert_eq!(candidate.inputs().records, "version 1");
    assert!(reg.commit(&candidate, &Default::default()).is_err());
    Ok(())
}

#[test]
fn a_discarded_check_cannot_complete_a_different_attempt_with_the_same_id() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let reg = Registry::new(dir.path());
    let first = reg.propose(app()?)?;
    let mut other = reg.propose(app()?)?;
    other.id = first.id.clone();
    std::thread::scope(|scope| -> Result<()> {
        let (entered, ready) = std::sync::mpsc::channel();
        let (release, proceed) = std::sync::mpsc::channel();
        let mut worker = None;
        let registry = &reg;
        let pending = reg.prepare(&first, "author", |effective| {
            reg.discard("counter", &first.id)?;
            worker = Some(scope.spawn(move || {
                registry.prepare(&other, "author", |source| {
                    entered.send(())?;
                    proceed.recv()?;
                    checked(source)
                })
            }));
            ready.recv_timeout(std::time::Duration::from_secs(5))?;
            checked(effective)
        });
        release.send(())?;
        let latest = worker.unwrap().join().unwrap();
        assert!(pending.is_err() && latest.is_ok());
        Ok(())
    })?;
    Ok(())
}

#[test]
fn a_removed_layer_cannot_change_ownership_after_restart_or_rollback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let reg = Registry::new(dir.path());
    let mut edit = reg.propose(app()?)?;
    let local = layer("", "// @add private\nkeep note = \"\" \"An unfinished sentence\"")?;
    edit.put(local.clone())?;
    reg.activate(&edit, "rae", checked)?;
    let mut next = reg.edit("counter")?;
    next.remove("count")?;
    reg.activate(&next, "rae", checked)?;
    let reg = Registry::new(dir.path());
    let mut revised = reg.edit("counter")?;
    let different = Layer::parse(&local.source().replace("\"local\"", "\"publisher\""))?;
    assert!(revised.put(different.clone()).is_err());
    revised.layers.push(different);
    assert!(reg.activate(&revised, "rae", checked).is_err());
    reg.activate(&reg.rollback("counter")?, "rae", checked)?;
    assert_eq!(reg.edit("counter")?.layers, vec![local]);
    Ok(())
}

#[test]
fn an_unlisted_offer_is_unavailable_to_installed_callers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let reg = Registry::new(dir.path());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/otalk/apps");
    let hours = reg.propose(Package::open(root.join("hours"))?)?;
    let initial = reg.activate(&hours, "rae", checked)?;
    let interface = hours.effective()?.compile(&[])?.interface();
    let billing = reg.propose(Package::open(root.join("billing"))?)?;
    reg.activate(&billing, "rae", |e| Ok(Proof::new(&e.compile(&[interface])?)))?;
    let mut next = reg.edit("hours")?;
    next.base.manifest.operations.clear();
    assert!(reg.activate(&next, "rae", checked).is_err());
    assert_eq!(reg.status("hours")?, initial);
    Ok(())
}

#[test]
fn adopting_a_layer_merges_header_edits_and_reports_setting_conflicts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let reg = Registry::new(dir.path());
    let mut draft = reg.propose(app()?)?;
    let old = layer(r#","settings":{"size":1}"#, "// @before buttons\nText(\"Old\")")?;
    draft.put(old.clone())?;
    let ours = Layer::parse(&old.source().replace("\"size\":1", "\"size\":2").replace("\"version\":1", "\"version\":1,\"requires\":[\"labels\"]"))?;
    draft.put(ours.clone())?;
    let fresh = old.source().replace("\"version\":1", "\"version\":2").replace("Old", "New");
    let incoming = Layer::parse(&fresh)?;
    let mut independent = draft.clone();
    assert!(independent.adopt(incoming, &BTreeMap::new())?.is_empty());
    assert_eq!(independent.layers[0].info().settings["size"], 2);
    assert_eq!(independent.layers[0].info().requires, ["labels"]);
    let competing = Layer::parse(&fresh.replace("\"size\":1", "\"size\":3"))?;
    let clashes = draft.adopt(competing.clone(), &BTreeMap::new())?;
    assert_eq!(clashes.len(), 1);
    assert_eq!(draft.layers[0], ours);
    let skip = BTreeMap::from([(clashes[0].key.clone(), Choice::Skip)]);
    assert!(draft.adopt(competing, &skip)?.is_empty());
    assert_eq!(draft.layers[0].info().settings["size"], 2);
    assert!(draft.layers[0].source().contains("New"));
    Ok(())
}

#[test]
fn a_rule_takes_changed_helpers_and_only_assets_named_by_its_source() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let reg = Registry::new(dir.path());
    let mut source = app()?;
    let text = str::from_utf8(&source.files["app.otalk"])?
        .replace("count += 1", "count += step() + extra()")
        .replace("// @id increment", "// @id step\nfn step() -> Int { 1 }\n// @end\n// @id extra\nfn extra() -> Int { 0 }\n// @end\n// @id increment");
    source.files.insert("app.otalk".into(), text.clone().into_bytes());
    source.manifest.assets.push("assets/private.bin".into());
    source.files.insert("assets/private.bin".into(), vec![255]);
    let mut draft = reg.propose(source)?;
    draft.base.files.insert("app.otalk".into(), text.replace("Int { 1 }", "Int { 2 }").into_bytes());
    let exported = draft.rule(&draft.effective()?.compile(&[])?, "countUp")?;
    assert!(exported.assets.is_empty());
    assert!(exported.source().contains("fn step() -> Int { 2 }"));
    assert!(!exported.source().contains("fn extra"));
    let mut addition = layer(
        r#","assets":["assets/private.bin","assets/icon.bin"]"#,
        r#"// @add label
fn label() -> Text for line label { "assets/icon.bin" }
// @spec
- Show a label {label}"#,
    )?;
    addition.assets.insert("assets/private.bin".into(), vec![255]);
    addition.assets.insert("assets/icon.bin".into(), vec![0]);
    draft.put(addition)?;
    let exported = draft.rule(&draft.effective()?.compile(&[])?, "label")?;
    assert_eq!(exported.info().assets, ["assets/icon.bin"]);
    assert!(!exported.assets.contains_key("assets/private.bin"));
    Ok(())
}
