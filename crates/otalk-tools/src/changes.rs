//! Keep the proposed text even when a module or a layer header is incomplete.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail, ensure};
use otalk_check::Expectation;
use otalk_lang::{
    Location, Program, SourceMap, Span, files,
    lex::{Tok, lex},
    parse::parse,
};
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

fn put_layer(draft: &mut Draft, path: &str, text: &str) -> Result<()> {
    check_path(path)?;
    let id = layer_name(path).context("Use a layer path.")?;
    let mut layer = Layer::parse(text)?;
    ensure!(layer.info().id == id, "Use the layer ID in the file name.");
    if let Some(old) = draft.layers.iter().find(|l| l.info().id == id) {
        layer.assets.clone_from(&old.assets);
    }
    draft.put(layer)
}

// Older editors stored layers in the files map. Replay those files
// first, then each operation in the order requested.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Slot {
    File(String),
    Operation(usize),
}

impl Changes {
    fn layer_text(&self, path: &str) -> Option<(Slot, &str)> {
        let last = self.operations.iter().enumerate().rev().find_map(|(i, edit)| match edit {
            Edit::Write { path: name, text } if name == path => Some((Slot::Operation(i), text.as_str())),
            _ => None,
        });
        last.or_else(|| self.files.get(path).map(|text| (Slot::File(path.to_owned()), text.as_str())))
    }

    // Stop at the same edit as Apply. Earlier layers already include
    // renames and copies. The rejected layer and later writes still have
    // their original text, even when the package cannot be previewed.
    fn pending_layer(&self, prefix: &mut Draft, path: &str) -> Option<(Slot, &str)> {
        let (stopped, _) = self.replay(prefix).err()?;
        self.layer_text(path).filter(|(slot, _)| *slot >= stopped)
    }

    fn write(&mut self, path: String, text: String, slot: Option<Slot>) -> Result<()> {
        if layer_name(&path).is_none() || matches!(slot, Some(Slot::File(_))) {
            self.files.insert(path, text);
            return Ok(());
        }
        if let Some(Slot::Operation(i)) = slot {
            self.operations[i] = Edit::Write { path, text };
        } else if let Some(Edit::Write { path: name, text: last }) = self.operations.last_mut()
            && *name == path
        {
            *last = text;
        } else {
            self.operations.push(Edit::Write { path, text });
        }
        // A short replacement can generate another full copy of the layer.
        let bytes = self.operations.iter().filter_map(|edit| if let Edit::Write { text, .. } = edit { Some(text.len()) } else { None }).sum::<usize>();
        ensure!(bytes <= crate::client::MAX_REQUEST, "The draft exceeds 4 MiB.");
        Ok(())
    }

    fn editable(&self, draft: &Draft, path: &str) -> Result<(String, Option<Slot>)> {
        if layer_name(path).is_some() || path == "manifest.json" {
            let mut prefix = draft.clone();
            if let Some((slot, text)) = self.pending_layer(&mut prefix, path) {
                return Ok((text.to_owned(), Some(slot)));
            }
            return Ok((read(&prefix, path)?, None));
        }
        let text = self.files.get(path).cloned().map_or_else(|| read(draft, path), Ok)?;
        Ok((text, None))
    }

    pub fn read(&self, draft: &Draft, path: &str) -> Result<String> {
        self.editable(draft, path).map(|(text, _)| text)
    }

    pub fn extend(&mut self, draft: &Draft, edits: &[Edit]) -> Result<()> {
        ensure!(!self.mapping, "Send another mapping proposal to revise this lens.");
        ensure!(!edits.is_empty() && self.operations.len() + edits.len() <= 256, "Use 1 to 256 edits per draft.");
        for edit in edits {
            match edit {
                Edit::Write { path, text } => {
                    check_path(path)?;
                    let slot = if layer_name(path).is_some() && self.layer_text(path).is_some() { self.pending_layer(&mut draft.clone(), path).map(|(slot, _)| slot) } else { None };
                    self.write(path.clone(), text.clone(), slot)?;
                }
                Edit::Replace { path, old, new } => {
                    check_path(path)?;
                    let (mut text, slot) = self.editable(draft, path)?;
                    // `match_indices` skips overlapping matches.
                    let at = text.find(old).filter(|&start| !old.is_empty() && text.rfind(old) == Some(start)).with_context(|| format!("The old text must match exactly once in {path}."))?;
                    text.replace_range(at..at + old.len(), new);
                    self.write(path.clone(), text, slot)?;
                }
                Edit::Check { rule, name, steps } => {
                    let (path, text) = put_check(self, draft, rule, name, steps)?;
                    self.write(path, text, None)?;
                }
                _ => self.operations.push(edit.clone()),
            }
        }
        Ok(())
    }

    pub fn apply(&self, mut draft: Draft) -> Result<Draft> {
        ensure!(draft.expected.as_ref() == Some(&self.base), "This draft belongs to a different revision.");
        self.replay(&mut draft).map_err(|(_, error)| error)?;
        Ok(draft)
    }

    fn replay(&self, draft: &mut Draft) -> Result<(), (Slot, anyhow::Error)> {
        for (path, text) in &self.files {
            let result = if layer_name(path).is_some() {
                put_layer(draft, path, text)
            } else {
                check_path(path).map(|()| {
                    draft.base.files.insert(path.clone(), text.as_bytes().to_vec());
                })
            };
            result.map_err(|error| (Slot::File(path.clone()), error))?;
        }
        for (i, edit) in self.operations.iter().enumerate() {
            apply_edit(draft, edit).map_err(|error| (Slot::Operation(i), error))?;
        }
        Ok(())
    }
}

fn apply_edit(draft: &mut Draft, edit: &Edit) -> Result<()> {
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
        Edit::Write { path, text } => put_layer(draft, path, text)?,
        Edit::Replace { .. } | Edit::Check { .. } => bail!("The saved draft contains an invalid edit."),
    }
    Ok(())
}

/// Edit a named check in its original module. A draft can add a module
/// or replace one that already contains a check with the same name.
fn put_check(changes: &Changes, draft: &Draft, line: &str, how: &str, steps: &str) -> Result<(String, String)> {
    let mut old = None;
    let mut search = |path: &str, text: &str, start: usize| -> Result<()> {
        let (file, problems) = parse(text);
        ensure!(problems.is_empty(), "Repair {path} before editing a named check.");
        for check in file.checks.iter().filter(|f| *f.line.text == *line && *f.how == *how) {
            ensure!(old.is_none(), "Give checks for {line} distinct names.");
            let body = check.body.at;
            old = Some((path.to_owned(), start + body.start as usize..start + body.end as usize));
        }
        Ok(())
    };
    let base = draft.base.files.iter().filter(|(path, _)| !changes.files.contains_key(*path)).map(|(path, bytes)| (path.as_str(), bytes.as_slice()));
    let edited = changes.files.iter().map(|(path, text)| (path.as_str(), text.as_bytes()));
    for (path, bytes) in base.chain(edited).filter(|(path, _)| files::is_checks(path) && !path.contains('/')) {
        search(path, str::from_utf8(bytes)?, 0)?;
    }

    // A duplicate can become active earlier in this batch or in the
    // draft being repaired. Use the same layer order as preview and apply.
    let pending = changes.operations.iter().any(|edit| matches!(edit, Edit::Duplicate { .. } | Edit::Rename { .. } | Edit::Remove { .. } | Edit::Toggle { .. } | Edit::Write { .. }))
        || changes.files.keys().any(|path| layer_name(path).is_some());
    let projected = pending.then(|| changes.apply(draft.clone())).transpose()?;
    let active = projected.as_ref().unwrap_or(draft);
    for layer in &active.layers {
        let id = &layer.info().id;
        if !active.disabled.contains(id)
            && let Some(body) = layer.checks_range()
        {
            search(&format!("layers/{id}.otalk"), &layer.source()[body.clone()], body.start)?;
        }
    }
    let escaped = how.replace('\\', "\\\\").replace('"', "\\\"").replace('{', "\\{").replace('\r', "\\r").replace('\n', "\\n");
    let block = otalk_lang::format_source(&format!("check {line} \"{escaped}\" {{\n{}\n}}", steps.trim_matches('\n')));
    let block = block.trim_end();
    let (one, errors) = parse(block);
    ensure!(
        errors.is_empty() && one.checks.len() == 1 && one.checks[0].at.of(block) == block && one.checks[0].line.text.as_ref() == line && one.checks[0].how.as_ref() == how,
        "Use a valid rule ID, name and one check body."
    );
    if let Some((path, body)) = old {
        let mut text = if layer_name(&path).is_some() { read(active, &path)? } else { changes.read(draft, &path)? };
        text.replace_range(body, one.checks[0].body.at.of(block));
        return Ok((path, text));
    }
    let mut text = changes.read(draft, files::CHECKS)?;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(block);
    text.push('\n');
    Ok((files::CHECKS.into(), text))
}

pub(crate) struct Predecessor {
    pub source: String,
    inserted: std::ops::Range<usize>,
    // Each copied fragment starts at this byte within the insertion.
    copies: Vec<(usize, Span)>,
}

impl Predecessor {
    pub fn locate(&self, span: Span, base: &SourceMap<'_>, draft: &SourceMap<'_>, draft_end: usize) -> Location {
        let start = span.start as usize;
        let end = span.end.max(span.start) as usize;
        // Checks follow the app and one newline in both compilations.
        if start > self.source.len() {
            let project = |byte| draft_end + (byte - self.source.len());
            return draft.locate(Span::new(project(start), project(end)));
        }
        if self.inserted.contains(&start) {
            let n = self.copies.partition_point(|(from, _)| *from <= start - self.inserted.start);
            let (from, original) = self.copies[n.saturating_sub(1)];
            let project = |byte: usize| {
                let offset = byte.saturating_sub(self.inserted.start + from);
                (original.start as usize + offset).min(original.end as usize)
            };
            return draft.locate(Span::new(project(start), project(end)));
        }
        // Remove the temporary settings before looking up old app code.
        let project = |byte: usize| byte - byte.saturating_sub(self.inserted.start).min(self.inserted.len());
        base.locate(Span::new(project(start), project(end)))
    }
}

/// A new check may branch on a setting the old view did not have. Add only
/// that setting's type, range and default to the isolated old compilation.
/// Keep every setup step so a broken fixture stays inconclusive.
pub(crate) fn predecessor(previous: &Program, now: &str, checks: &str) -> Predecessor {
    let earlier = &previous.source[..previous.ends];
    let mut result = Predecessor { source: earlier.to_owned(), inserted: 0..0, copies: Vec::new() };
    // A state or keep with the same name still belongs to the old app.
    // Adding the setting would declare that name twice.
    let names: BTreeSet<_> = previous.globals.iter().filter(|g| !g.own).map(|g| &g.name).collect();
    let used: BTreeSet<_> = checks.split(|c: char| !(c.is_alphanumeric() || c == '_')).collect();
    let (new, _) = parse(now);
    let mut more = String::new();
    for setting in new.app.iter().flat_map(|a| &a.settings) {
        if used.contains(setting.name.text.as_ref()) && !names.contains(&setting.name.text) {
            let copied = Span { start: setting.at.start, end: setting.default.at.end };
            more.push_str("\n    ");
            result.copies.push((more.len(), copied));
            more.push_str(copied.of(now));
            for (i, line) in setting.lines.iter().enumerate() {
                more.push_str(if i == 0 { " { for line " } else { ", " });
                result.copies.push((more.len(), line.at));
                more.push_str(&line.text);
            }
            if !setting.lines.is_empty() {
                more.push_str(" }");
            }
            more.push('\n');
        }
    }
    // A comment between the app name and its body can contain braces.
    if !more.is_empty()
        && let Ok(tokens) = lex(earlier)
        && let Some(header) = tokens.windows(3).find(|header| {
            matches!(&header[0].tok, Tok::Name(word) if word.as_ref() == "app") && matches!(&header[1].tok, Tok::Name(name) if name == &previous.name) && header[2].tok == Tok::Sign("{")
        })
    {
        let start = header[2].at.end as usize;
        result.inserted = start..start + more.len();
        result.source.insert_str(start, &more);
    }
    result
}
