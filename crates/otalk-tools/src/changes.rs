//! Keep the proposed text even when a module or a layer header is incomplete.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail, ensure};
use otalk_check::Expectation;
use otalk_lang::{files, parse::parse};
use otalk_package::{Draft, Layer, LayerAction};
use serde::{Deserialize, Serialize};

use crate::Edit;

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Changes {
    pub base: String,
    pub expect: Vec<Expectation>,
    #[serde(default)]
    pub mapping: bool,
    pub(super) files: BTreeMap<String, String>,
    pub(super) operations: Vec<Edit>,
}

fn layer_name(path: &str) -> Option<&str> {
    path.strip_prefix("layers/")?.strip_suffix(".otalk")
}

fn check_path(path: &str) -> Result<()> {
    ensure!(
        path.len() <= 240 && path.split('/').all(|part| !part.is_empty() && !part.starts_with('.') && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))),
        "Choose a package-relative source path."
    );
    ensure!(
        matches!(path, files::APP | files::CHECKS | "spec.md")
            || files::is_name(path)
            || layer_name(path).is_some_and(|id| !id.contains('/'))
            || (path.starts_with("catalogs/") || path.starts_with("fixtures/")) && path.ends_with(".json"),
        "Choose an otalk module, layer, catalog, fixture or spec.md."
    );
    Ok(())
}

pub(crate) fn read(draft: &Draft, path: &str) -> Result<String> {
    if path == "manifest.json" {
        return Ok(serde_json::to_string_pretty(&draft.base.manifest)?);
    }
    check_path(path)?;
    if let Some(id) = layer_name(path) {
        let layer = draft.layers.iter().find(|layer| layer.info().id == id).context("No layer has this ID.")?;
        return Ok(layer.source().into());
    }
    let bytes = draft.base.files.get(path).context("This module is missing.")?;
    Ok(str::from_utf8(bytes)?.to_owned())
}

pub(crate) fn layer_action(edit: &Edit) -> Result<LayerAction> {
    match edit {
        Edit::Toggle { layer, enabled } => Ok(LayerAction::Toggle { layer: layer.clone(), enabled: *enabled }),
        Edit::Remove { layer } => Ok(LayerAction::Remove { layer: layer.clone() }),
        Edit::Reorder { layers } => Ok(LayerAction::Reorder { layers: layers.clone() }),
        Edit::Rename { layer, name } => Ok(LayerAction::Rename { layer: layer.clone(), name: name.clone() }),
        Edit::Duplicate { layer, id, name } => Ok(LayerAction::Duplicate { layer: layer.clone(), id: id.clone(), name: name.clone() }),
        _ => bail!("Choose toggle, remove, reorder, rename or duplicate to plan a layer edit."),
    }
}

impl Changes {
    pub fn read(&self, draft: &Draft, path: &str) -> Result<String> {
        self.files.get(path).cloned().map_or_else(|| read(draft, path), Ok)
    }

    pub fn extend(&mut self, draft: &Draft, edits: &[Edit]) -> Result<()> {
        ensure!(!self.mapping, "Send another mapping proposal to revise this lens.");
        ensure!(!edits.is_empty() && self.operations.len() + edits.len() <= 256, "Use 1 to 256 edits per draft.");
        for edit in edits {
            match edit {
                Edit::Write { path, text } => {
                    check_path(path)?;
                    self.files.insert(path.clone(), text.clone());
                }
                Edit::Replace { path, old, new } => {
                    check_path(path)?;
                    let text = self.read(draft, path)?;
                    ensure!(!old.is_empty() && text.match_indices(old).take(2).count() == 1, "The old text must match exactly once in {path}.");
                    self.files.insert(path.clone(), text.replacen(old, new, 1));
                }
                Edit::Check { rule, name, steps } => {
                    let checks = self.read(draft, files::CHECKS)?;
                    self.files.insert(files::CHECKS.into(), put_check(&checks, rule, name, steps)?);
                }
                _ => self.operations.push(edit.clone()),
            }
        }
        Ok(())
    }

    pub fn apply(&self, mut draft: Draft) -> Result<Draft> {
        ensure!(draft.expected.as_ref() == Some(&self.base), "This draft belongs to a different revision.");
        for (path, text) in &self.files {
            check_path(path)?;
            if let Some(id) = layer_name(path) {
                let mut layer = Layer::parse(text)?;
                ensure!(layer.info().id == id, "Use the layer ID in the file name.");
                if let Some(old) = draft.layers.iter().find(|l| l.info().id == id) {
                    layer.assets.clone_from(&old.assets);
                }
                draft.put(layer)?;
            } else {
                draft.base.files.insert(path.clone(), text.as_bytes().to_vec());
            }
        }
        for edit in &self.operations {
            match edit {
                Edit::Setting { name, value } => {
                    if value.is_null() {
                        draft.settings.remove(name);
                    } else {
                        draft.settings.insert(name.clone(), value.clone());
                    }
                }
                Edit::Asset { path, bytes } => {
                    ensure!(path.starts_with("assets/"), "Put the asset in assets/.");
                    if !draft.base.manifest.assets.contains(path) {
                        draft.base.manifest.assets.push(path.clone());
                    }
                    draft.base.files.insert(path.clone(), bytes.clone());
                }
                Edit::Access { declaration } => {
                    if !draft.base.manifest.access.contains(declaration) {
                        draft.base.manifest.access.push(declaration.clone());
                    }
                }
                Edit::Dependency { app, version } => {
                    draft.base.manifest.dependencies.insert(app.clone(), *version);
                }
                Edit::Toggle { .. } | Edit::Remove { .. } | Edit::Reorder { .. } | Edit::Duplicate { .. } | Edit::Rename { .. } => draft.apply_layer(&layer_action(edit)?)?,
                Edit::Write { .. } | Edit::Replace { .. } | Edit::Check { .. } => bail!("The saved draft contains an invalid edit."),
            }
        }
        Ok(draft)
    }
}

/// Replace one named check in place. Preserve unrelated examples and helpers.
fn put_check(checks: &str, line: &str, how: &str, steps: &str) -> Result<String> {
    let (file, problems) = parse(checks);
    ensure!(problems.is_empty(), "Repair checks.otalk before editing a named check.");
    let mut found = file.checks.iter().filter(|f| *f.line.text == *line && *f.how == *how);
    let old = found.next();
    ensure!(found.next().is_none(), "Give checks for {line} distinct names.");
    let escaped = how.replace('\\', "\\\\").replace('"', "\\\"").replace('{', "\\{");
    let steps: String = steps.trim_matches('\n').lines().map(|l| format!("    {l}").trim_end().to_string() + "\n").collect();
    let block = format!("check {line} \"{escaped}\" {{\n{steps}}}");
    let (one, errors) = parse(&block);
    ensure!(
        errors.is_empty() && one.checks.len() == 1 && one.checks[0].at.of(&block) == block && one.checks[0].line.text.as_ref() == line && one.checks[0].how.as_ref() == how,
        "Use a valid rule ID, name and one check body."
    );
    let mut text = checks.to_owned();
    if let Some(c) = old {
        text.replace_range(c.at.start as usize..c.body.at.end as usize, &block);
    } else {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&block);
        text.push('\n');
    }
    Ok(text)
}

/// A new check may branch on a setting the old view did not have. Add only
/// that setting's type, range and default to the isolated old compilation.
/// Keep every setup step so a broken fixture stays inconclusive.
pub(crate) fn predecessor(earlier: &str, now: &str, checks: &str) -> String {
    let (old, _) = parse(earlier);
    let Some(old) = old.app else { return earlier.into() };
    let names: BTreeSet<_> = old.settings.iter().map(|s| &s.name.text).collect();
    let used: BTreeSet<_> = checks.split(|c: char| !(c.is_alphanumeric() || c == '_')).collect();
    let (new, _) = parse(now);
    let mut more = String::new();
    for setting in new.app.iter().flat_map(|a| &a.settings) {
        if used.contains(setting.name.text.as_ref()) && !names.contains(&setting.name.text) {
            let lines = setting.lines.iter().map(|l| &*l.text).collect::<Vec<_>>();
            let tag = if lines.is_empty() { String::new() } else { format!(" {{ for line {} }}", lines.join(", ")) };
            more.push_str(&format!("\n    {}{tag}\n", &now[setting.at.start as usize..setting.default.at.end as usize]));
        }
    }
    let mut source = earlier.to_owned();
    let end = old.at.end as usize;
    if !more.is_empty()
        && let Some(at) = earlier[end..].find('{')
    {
        source.insert_str(end + at + 1, &more);
    }
    source
}
