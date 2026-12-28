//! Edit the hosted client's shortcut layer. Rex decides the order of
//! effective bindings. Replacing a lower binding removes only that command.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex},
};

use olo_kit::{
    Child, Cx, Element, FontWeight, InteractiveElement as _, KeyDownEvent, ParentElement as _, Styled as _, View, WindowHandle, WindowOptions, div, metrics as m, px, style,
    widgets::{Button, Column, ColumnListView, ListModel, MenuField, StringView, TextControl, TextField, TextFieldEvent, text_field},
};
use olo_rex_client::{KeymapBinding, KeymapLayer, KeymapRemoval};
use serde_json::Value;

use super::{KeymapEngine, action_catalog, action_spec, decode_action, overrides, parse_keys};
use crate::ui::{self, automation::CommandTarget};

#[cfg(test)]
#[path = "editor_tests.rs"]
mod tests;

/// The hosted app supplies the browser layout. Only this window sees
/// the selected row, command arguments and unpublished edits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandBrowser {
    pub title: String,
    pub palette: String,
    pub hint: String,
    pub command: String,
    pub shortcut: String,
    pub source: String,
    pub arguments: String,
    pub empty: String,
    pub categories: Vec<(String, String)>,
    pub tools: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tool {
    Reload,
    Reset,
    Remove,
    Run,
    Save,
}

impl Tool {
    fn named(id: &str) -> Option<Self> {
        Some(match id {
            "reload" => Self::Reload,
            "reset" => Self::Reset,
            "remove" => Self::Remove,
            "run" => Self::Run,
            "save" => Self::Save,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Reload => "Reload",
            Self::Reset => "Reset",
            Self::Remove => "Remove",
            Self::Run => "Run",
            Self::Save => "Save",
        }
    }

    // An edited caption must still say what pressing the button does.
    fn caption(self, label: &str) -> String {
        let title = olo_kit::words::tr(self.name());
        if label == self.name() || label == title { title.to_owned() } else { format!("{title} · {label}") }
    }
}

impl CommandBrowser {
    fn clean(mut self) -> Self {
        fn valid(text: &str) -> bool {
            !text.trim().is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
        }
        for (text, fallback) in [
            (&mut self.title, "Olo Rex Client Commands and Shortcuts"),
            (&mut self.palette, "Olo Rex Client Command Palette"),
            (&mut self.hint, "Find a command, shortcut or source…"),
            (&mut self.command, "Command"),
            (&mut self.shortcut, "Shortcut"),
            (&mut self.source, "Source"),
            (&mut self.arguments, "Arguments"),
            (&mut self.empty, "No matching commands"),
        ] {
            if !valid(text) {
                *text = fallback.into();
            }
        }
        let mut labels = HashSet::new();
        let mut filters = HashSet::new();
        self.categories.truncate(64);
        self.categories.retain(|(label, rule)| {
            if !valid(label) || !valid(rule) || labels.contains(label) || !filters.insert(rule.clone()) {
                return false;
            }
            labels.insert(label.clone())
        });
        let mut tools = HashSet::new();
        self.tools.retain(|(label, id)| valid(label) && Tool::named(id).is_some_and(|tool| tools.insert(tool)));
        self
    }

    fn buttons(&self) -> impl Iterator<Item = (Tool, &str)> {
        self.tools.iter().filter_map(|(label, id)| Some((Tool::named(id)?, label.as_str())))
    }

    fn offers(&self, wanted: Tool) -> bool {
        self.buttons().any(|(tool, _)| tool == wanted)
    }

    fn follow(&self, old: &Self, index: usize) -> usize {
        old.categories.get(index).and_then(|(_, filter)| self.categories.iter().position(|(_, f)| f == filter)).unwrap_or(0)
    }

    fn visible(&self, index: usize, rows: &[Row], layer: &KeymapLayer, query: &str) -> Vec<usize> {
        let Some((_, rule)) = self.categories.get(index) else { return vec![] };
        let terms: Vec<_> = rule.split('|').map(str::trim).collect();
        let changed = terms.contains(&"custom").then(|| layer.bindings.iter().map(|b| b.action.as_str()).chain(layer.removals.iter().filter_map(|r| r.action.as_deref())).collect::<HashSet<_>>());
        rows.iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let matches = terms.iter().any(|&term| match term {
                    "all" => true,
                    "bound" => !row.sequence.is_empty(),
                    "unbound" => row.sequence.is_empty(),
                    "custom" => changed.as_ref().is_some_and(|names| names.contains(row.action.as_str())),
                    "server" => !row.forwarded && row.server,
                    id => id == row.action || action_spec(&row.action).is_some_and(|spec| id == spec.id || id == spec.category),
                });
                (matches && (query.is_empty() || [&row.title, &row.action, &row.sequence, &row.source].iter().any(|s| s.to_lowercase().contains(query)))).then_some(i)
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Browser {
    Shortcuts,
    Palette(ui::WinId),
}

impl Browser {
    fn title(self, layout: &CommandBrowser) -> &str {
        match self {
            Self::Shortcuts => &layout.title,
            Self::Palette(_) => &layout.palette,
        }
    }

    fn tools(self, layout: &CommandBrowser) -> impl Iterator<Item = (Tool, &str)> {
        layout.buttons().filter(move |(tool, _)| self == Self::Shortcuts || *tool == Tool::Run)
    }

    fn runnable(self, row: &Row) -> bool {
        if row.forwarded {
            return false;
        }
        let Some(spec) = action_spec(&row.action) else { return row.server };
        match self {
            Self::Shortcuts => !matches!(spec.id, "client.shortcuts.edit" | "client.key.forward"),
            Self::Palette(_) => spec.palette && spec.id != "client.palette.toggle",
        }
    }
}

struct Editors {
    current: Option<Arc<CommandBrowser>>,
    windows: Vec<(Browser, WindowHandle<Editor>)>,
}

impl Editors {
    fn accepts(&self, rendered: &Arc<CommandBrowser>) -> bool {
        self.current.as_ref().is_some_and(|current| Arc::ptr_eq(current, rendered))
    }
}

static EDITORS: Mutex<Editors> = Mutex::new(Editors { current: None, windows: Vec::new() });

/// Publish a new approved layout to every open editor in this profile.
pub fn set_command_browser(browser: CommandBrowser) {
    let mut editors = EDITORS.lock().unwrap_or_else(|e| e.into_inner());
    if editors.current.as_deref() == Some(&browser) {
        return;
    }
    let browser = browser.clean();
    if editors.current.as_deref() == Some(&browser) {
        return;
    }
    let browser = Arc::new(browser);
    editors.current = Some(browser.clone());
    editors.windows.retain(|(_, w)| w.is_open());
    for (_, window) in &editors.windows {
        window.messenger().send(Msg::Layout(browser.clone()));
    }
}

pub(crate) fn open_shortcuts(id: ui::WinId) -> Result<(), String> {
    open(id, Browser::Shortcuts)
}

pub(crate) fn toggle_palette(id: ui::WinId) -> Result<(), String> {
    let kind = Browser::Palette(id);
    let mut editors = EDITORS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(index) = editors.windows.iter().position(|(k, w)| *k == kind && w.is_open()) {
        editors.windows.swap_remove(index).1.close();
        return Ok(());
    }
    drop(editors);
    open(id, kind)
}

fn open(id: ui::WinId, kind: Browser) -> Result<(), String> {
    let dir = crate::alternate::profile().ok_or("Shortcuts require a hosted workspace.")?;
    let owner = CommandTarget::capture(id)?;
    let mut editors = EDITORS.lock().unwrap_or_else(|e| e.into_inner());
    let browser = editors.current.clone().filter(|b| !b.categories.is_empty()).ok_or("This workspace has no command browser.")?;
    if kind != Browser::Shortcuts && !browser.offers(Tool::Run) {
        return Err("This workspace has no Run button.".into());
    }
    let options = WindowOptions::new(kind.title(&browser).to_owned(), 632., 472.).min_size(490., 340.).floating();
    let window = olo_kit::open_window(options, move |cx| Editor::new(owner, dir, kind, browser, cx));
    editors.windows.push((kind, window));
    Ok(())
}

#[derive(Clone, PartialEq)]
struct Row {
    action: String,
    title: String,
    sequence: String,
    args: Option<Value>,
    source: String,
    forwarded: bool,
    server: bool,
}

fn sequence(mode: Option<&str>, keys: &[String]) -> String {
    match mode.filter(|name| !name.is_empty()) {
        Some(mode) => format!("{mode}/{}", keys.join(">")),
        None => keys.join(">"),
    }
}

fn split(text: &str) -> (Option<&str>, &str) {
    if let Some((mode, rest)) = text.split_once('/')
        && !mode.is_empty()
        && !mode.contains(['+', '>'])
    {
        return (Some(mode), rest);
    }
    (None, text)
}

fn rows(engine: &KeymapEngine, layer: &KeymapLayer) -> Vec<Row> {
    let mut names = HashMap::new();
    let mut show_unbound = HashSet::new();
    for spec in action_catalog().iter().filter(|a| a.supported) {
        names.insert(spec.id, (spec.title, "Client", false));
        show_unbound.insert(spec.id);
        for &name in spec.aliases {
            names.insert(name, (spec.title, "Client", false));
        }
    }
    for a in engine.server_actions().filter(|a| action_spec(&a.name).is_none()) {
        names.insert(a.name.as_str(), (a.title.as_deref().unwrap_or(&a.name), a.source.as_deref().or(a.kind.as_deref()).unwrap_or("Server"), true));
        show_unbound.insert(a.name.as_str());
    }
    // Reset needs a row even after removing the last shortcut for an alias.
    for name in layer.removals.iter().filter_map(|r| r.action.as_deref()) {
        names.entry(name).or_insert((name, "Unavailable", false));
        show_unbound.insert(name);
    }
    let mut result = Vec::new();
    let mut active = HashSet::new();
    for (mode, data) in &engine.modes {
        for binding in &data.bindings {
            let Some(&(title, source, server)) = names.get(binding.action.as_str()) else { continue };
            show_unbound.remove(binding.action.as_str());
            let sequence = sequence(Some(mode), &binding.wire);
            if !layer.bindings.is_empty() {
                active.insert((binding.action.as_str(), mode.as_str(), binding.keys.clone(), binding.args.as_ref().map(Value::to_string)));
            }
            result.push(Row {
                action: binding.action.clone(),
                title: title.into(),
                sequence,
                args: binding.args.clone(),
                source: binding.source.clone().unwrap_or_else(|| source.into()),
                forwarded: binding.block_type.is_some(),
                server,
            });
        }
    }
    // A disconnected client can still remove or reset saved shortcuts.
    for binding in &layer.bindings {
        let sequence = sequence(binding.mode.as_deref(), &binding.keys);
        show_unbound.remove(binding.action.as_str());
        // The server can spell a saved Win+F as cmd+f.
        if parse_keys(&binding.keys)
            .is_some_and(|(keys, _)| active.contains(&(binding.action.as_str(), binding.mode.as_deref().unwrap_or_default(), keys, binding.args.as_ref().map(Value::to_string))))
        {
            continue;
        }
        let (title, _, server) = names.get(binding.action.as_str()).copied().unwrap_or((binding.action.as_str(), "", false));
        result.push(Row { action: binding.action.clone(), title: title.into(), sequence, args: binding.args.clone(), source: layer.name.clone(), forwarded: false, server });
    }
    for name in show_unbound {
        let (title, source, server) = names[name];
        result.push(Row { action: name.into(), title: title.into(), sequence: String::new(), args: None, source: source.into(), forwarded: false, server });
    }
    result.sort_by(|a, b| (&a.title, &a.action, &a.sequence).cmp(&(&b.title, &b.action, &b.sequence)));
    result
}

fn selection(rows: &[Row], visible: &[usize], keep: Option<&Row>) -> Option<usize> {
    let Some(old) = keep else { return (!visible.is_empty()).then_some(0) };
    visible
        .iter()
        .enumerate()
        .filter(|(_, index)| rows[**index].action == old.action)
        .min_by_key(|(_, index)| (rows[**index].sequence != old.sequence, rows[**index].args != old.args))
        .map(|(position, _)| position)
}

fn argument_hint(engine: &KeymapEngine, name: &str) -> String {
    let schema = match action_spec(name) {
        Some(_) if name.starts_with("window.select_") => None,
        Some(spec) => spec.args_schema.as_ref(),
        None => engine.server_actions().find(|a| a.name == name).and_then(|a| a.args.as_ref()),
    };
    let Some(schema) = schema else { return "No arguments".into() };
    if let Some(keys) = schema["required"].as_array().filter(|v| !v.is_empty()) {
        return format!("JSON with {}", keys.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "));
    }
    if schema["minProperties"].as_u64().unwrap_or_default() > 0 { "JSON object".into() } else { "Optional JSON object".into() }
}

fn arguments(engine: &KeymapEngine, action: &str, text: &str) -> Result<Option<Value>, String> {
    let args: Option<Value> = if text.trim().is_empty() { None } else { Some(serde_json::from_str(text).map_err(|e| format!("Invalid arguments. {e}"))?) };
    if args.as_ref().is_some_and(|a| !a.is_object()) {
        return Err("Enter a JSON object for the arguments.".into());
    }
    if action_spec(action).is_some() {
        let command = decode_action(action, args.clone())?;
        if command.id == "client.mode.enter"
            && let Some(args) = &command.args
            && !args["name"].as_str().is_some_and(|name| engine.has_mode(name))
        {
            return Err("Choose a mode defined by the current Rex configuration.".into());
        }
    } else {
        let spec = engine.server_actions().find(|a| a.name == action).ok_or("That server command is no longer available.")?;
        if let Some(keys) = spec.args.as_ref().and_then(|v| v["required"].as_array()) {
            for key in keys.iter().filter_map(Value::as_str) {
                if args.as_ref().is_none_or(|v| v.get(key).is_none()) {
                    return Err(format!("{action} requires {key}."));
                }
            }
        }
    }
    Ok(args)
}

#[derive(Clone, Copy, PartialEq)]
enum Edit {
    Save,
    Remove,
    Reset,
}

struct Proposal {
    layer: KeymapLayer,
    conflict: Option<String>,
}

fn propose(engine: &KeymapEngine, mut layer: KeymapLayer, old: &Row, edit: Edit, input: &str, args: &str) -> Result<Proposal, String> {
    if old.forwarded {
        return Err("This shortcut belongs to the focused block.".into());
    }
    if edit == Edit::Reset {
        layer.bindings.retain(|b| b.action != old.action);
        layer.removals.retain(|r| r.action.as_deref() != Some(&old.action));
        return Ok(Proposal { layer, conflict: None });
    }
    if !old.sequence.is_empty() {
        let count = layer.bindings.len();
        let (mode, keys) = split(&old.sequence);
        let parsed = parse_keys(&[keys.to_owned()]).map(|(keys, _)| keys);
        layer.bindings.retain(|b| b.action != old.action || b.args != old.args || b.mode.as_deref() != mode || parsed.is_none() || parse_keys(&b.keys).map(|(keys, _)| keys) != parsed);
        if layer.bindings.len() == count {
            let keys = keys.split('>').map(str::to_owned).collect();
            layer.removals.push(KeymapRemoval { keys, mode: mode.map(str::to_owned), action: Some(old.action.clone()) });
        }
    }
    let mut conflict = None;
    if edit == Edit::Save {
        let args = arguments(engine, &old.action, args)?;
        let (mode, wire) = split(input.trim());
        if let Some(mode) = mode
            && !engine.has_mode(mode)
        {
            return Err(format!("Unknown shortcut mode “{mode}”."));
        }
        let (keys, wire) = parse_keys(&[wire.to_owned()]).ok_or("Enter a shortcut such as ctrl+b>s.")?;
        if let Some(data) = engine.modes.get(mode.unwrap_or_default()) {
            for other in &data.bindings {
                if other.action == old.action && other.args == old.args && sequence(mode, &other.wire) == old.sequence {
                    continue;
                }
                if other.keys.starts_with(&keys) || keys.starts_with(&other.keys) {
                    conflict = Some(other.action.clone());
                    break;
                }
            }
        }
        layer.bindings.push(KeymapBinding { keys: wire, mode: mode.map(str::to_owned), action: old.action.clone(), args, ..Default::default() });
    }
    Ok(Proposal { layer, conflict })
}

enum Msg {
    Layout(Arc<CommandBrowser>),
    Filter,
    Saved(Result<overrides::Stored, String>, Result<(), String>),
}

struct Editor {
    owner: CommandTarget,
    kind: Browser,
    browser: Arc<CommandBrowser>,
    category: usize,
    dir: &'static Path,
    stored: overrides::Stored,
    list: ListModel,
    rows: Vec<Row>,
    visible: Vec<usize>,
    revision: u64,
    query: String,
    filter: Child<TextField>,
    shortcut: Child<TextField>,
    args: Child<TextField>,
    status: String,
    pending: Option<(String, String, String)>,
    busy: bool,
}

impl Editor {
    fn new(owner: CommandTarget, dir: &'static Path, kind: Browser, browser: Arc<CommandBrowser>, cx: &mut Cx<Self>) -> Self {
        let filter = text_field(cx, |f| f.name("Filter commands").hint(browser.hint.clone()));
        cx.subscribe(&filter, |_: &mut Self, e: &TextFieldEvent, cx| {
            if matches!(e, TextFieldEvent::Changed) {
                cx.send(Msg::Filter);
            }
        });
        filter.focus(cx);
        let mut this = Self {
            owner,
            kind,
            dir,
            stored: overrides::current(),
            list: ListModel::new(false),
            rows: Vec::new(),
            visible: Vec::new(),
            revision: 0,
            query: String::new(),
            filter,
            shortcut: text_field(cx, |f| f.name(browser.shortcut.clone()).hint("ctrl+b>s or resize/left")),
            args: text_field(cx, |f| f.name(browser.arguments.clone()).hint("Optional JSON object")),
            browser,
            category: 0,
            status: String::new(),
            pending: None,
            busy: false,
        };
        this.refresh(cx);
        this
    }

    fn refresh(&mut self, cx: &mut Cx<Self>) {
        let keep = self.selected().cloned();
        let details = {
            let host = ui::the_hub().state.lock().unwrap_or_else(|e| e.into_inner());
            host.hosts.get("local").and_then(|h| h.keymap_config.as_ref()).map(|c| format!("Local configuration {}", c.generation))
        };
        {
            let app = ui::app();
            self.rows = rows(&app.keymap, &self.stored.layer);
            self.rows.retain(|row| (self.kind == Browser::Shortcuts || self.kind.runnable(row)) && action_spec(&row.action).is_none_or(|spec| spec.supports_connection(self.owner.connection())));
            self.status = self
                .stored
                .error
                .clone()
                .or_else(|| app.keymap.diagnostics.first().map(|d| format!("{} · {}", d.source.as_deref().unwrap_or("Rex"), d.message)))
                .or(details)
                .unwrap_or_else(|| "Waiting for a local Rex configuration.".into());
        }
        self.filter(keep.as_ref(), false, cx);
    }

    fn filter(&mut self, keep: Option<&Row>, live: bool, cx: &mut Cx<Self>) {
        self.revision += 1;
        self.query = self.filter.read(cx).text().trim().to_lowercase();
        self.visible = self.browser.visible(self.category, &self.rows, &self.stored.layer, &self.query);
        self.list = ListModel::new(false);
        let next = if live { keep.and_then(|row| self.visible.iter().position(|&i| self.rows[i] == *row)) } else { selection(&self.rows, &self.visible, keep) };
        if let Some(index) = next {
            self.list.select_row(index);
            if index > 0 {
                self.list.scroll().reveal_span(px(index as f32 * m::LIST_ROW), px((index + 1) as f32 * m::LIST_ROW));
            }
        }
        if live && next.is_some() {
            // Keep the shortcut draft, argument selection and Undo history.
            self.update_fields(cx);
            cx.invalidate();
        } else {
            self.choose(cx);
        }
    }

    fn selected(&self) -> Option<&Row> {
        self.rows.get(*self.visible.get(self.list.selected_row()?)?)
    }

    fn choose(&mut self, cx: &mut Cx<Self>) {
        self.pending = None;
        let row = self.selected();
        let shortcut = row.map(|r| r.sequence.clone()).unwrap_or_default();
        let args = row.and_then(|r| r.args.as_ref()).map(Value::to_string).unwrap_or_default();
        let hint = row.map(|r| argument_hint(&ui::app().keymap, &r.action)).unwrap_or_default();
        self.shortcut.update(cx, |f, cx| f.set_text(shortcut, cx));
        self.args.update(cx, |f, cx| {
            f.set_hint(hint, cx);
            f.set_text(args, cx);
        });
        self.update_fields(cx);
        cx.invalidate();
    }

    fn update_fields(&mut self, cx: &mut Cx<Self>) {
        let shortcut = self.enabled(Tool::Save);
        let args = shortcut || self.enabled(Tool::Run);
        self.shortcut.update(cx, |f, cx| f.set_enabled(shortcut, cx));
        self.args.update(cx, |f, cx| f.set_enabled(args, cx));
    }

    fn enabled(&self, tool: Tool) -> bool {
        if self.busy || !self.kind.tools(&self.browser).any(|(action, _)| action == tool) {
            return false;
        }
        if tool == Tool::Reload {
            return true;
        }
        let Some(row) = self.selected().filter(|r| !r.forwarded) else { return false };
        if tool == Tool::Run {
            return self.kind.runnable(row);
        }
        self.stored.error.is_none()
            && match tool {
                Tool::Remove => !row.sequence.is_empty(),
                Tool::Reset => self.stored.layer.bindings.iter().any(|b| b.action == row.action) || self.stored.layer.removals.iter().any(|b| b.action.as_ref() == Some(&row.action)),
                Tool::Save => true,
                _ => false,
            }
    }

    fn activate(&mut self, tool: Tool, cx: &mut Cx<Self>) {
        // A click can be queued when a source edit removes its tool.
        if !self.enabled(tool) || !EDITORS.lock().unwrap_or_else(|e| e.into_inner()).accepts(&self.browser) {
            return;
        }
        match tool {
            Tool::Reload => self.write(None, cx),
            Tool::Reset => self.edit(Edit::Reset, cx),
            Tool::Remove => self.edit(Edit::Remove, cx),
            Tool::Run => self.run(cx),
            Tool::Save => self.edit(Edit::Save, cx),
        }
    }

    fn run(&mut self, cx: &mut Cx<Self>) {
        if self.query != self.filter.read(cx).text().trim().to_lowercase() {
            return;
        }
        let Some(row) = self.selected() else { return };
        if self.busy || !self.kind.runnable(row) {
            return;
        }
        let checked = arguments(&ui::app().keymap, &row.action, self.args.read(cx).text());
        match checked {
            Ok(args) => {
                self.owner.run(row.action.clone(), args);
                self.busy = true;
                cx.request_close();
            }
            Err(e) => {
                self.status = e;
                cx.invalidate();
            }
        }
    }

    fn edit(&mut self, edit: Edit, cx: &mut Cx<Self>) {
        if self.busy || self.query != self.filter.read(cx).text().trim().to_lowercase() {
            return;
        }
        let Some(row) = self.selected() else { return };
        let input = self.shortcut.read(cx).text().to_owned();
        let args = self.args.read(cx).text().to_owned();
        let proposal = propose(&ui::app().keymap, self.stored.layer.clone(), row, edit, &input, &args);
        let proposal = match proposal {
            Err(reason) => {
                self.status = reason;
                cx.invalidate();
                return;
            }
            Ok(proposal) => proposal,
        };
        if let Some(other) = proposal.conflict {
            let key = (input, args, other.clone());
            if self.pending.as_ref() != Some(&key) {
                self.pending = Some(key);
                self.status = format!("Save again to give this shortcut priority over {other}.");
                cx.invalidate();
                return;
            }
        }
        self.write(Some(proposal.layer), cx);
    }

    fn write(&mut self, layer: Option<KeymapLayer>, cx: &mut Cx<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.pending = None;
        self.status = if layer.is_some() { "Saving shortcuts…" } else { "Reloading shortcuts…" }.into();
        self.update_fields(cx);
        cx.invalidate();
        let to = cx.messenger();
        let dir = self.dir;
        let stored = self.stored.clone();
        ui::the_hub().rt.spawn(async move {
            static WRITER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
            let _guard = WRITER.lock().await;
            let saved = tokio::task::spawn_blocking(move || overrides::update(dir, &stored, layer)).await.unwrap_or_else(|e| Err(e.to_string()));
            let refresh = if saved.is_ok() { overrides::refresh().await } else { Ok(()) };
            to.send(Msg::Saved(saved, refresh));
        });
    }
}

impl View for Editor {
    type Message = Msg;

    fn message(&mut self, msg: Msg, cx: &mut Cx<Self>) {
        match msg {
            Msg::Layout(browser) => {
                let keep = self.selected().cloned();
                self.category = browser.follow(&self.browser, self.category);
                self.pending = None;
                if self.kind != Browser::Shortcuts && (!browser.offers(Tool::Run) || browser.categories.is_empty()) {
                    cx.request_close();
                    return;
                }
                cx.set_window_title(self.kind.title(&browser).to_owned());
                self.filter.update(cx, |f, cx| f.set_hint(browser.hint.clone(), cx));
                self.shortcut.update(cx, |f, cx| f.set_name(browser.shortcut.clone(), cx));
                self.args.update(cx, |f, cx| f.set_name(browser.arguments.clone(), cx));
                self.browser = browser;
                self.filter(keep.as_ref(), true, cx);
            }
            Msg::Filter => self.filter(None, false, cx),
            Msg::Saved(saved, refreshed) => {
                self.busy = false;
                match saved {
                    Err(error) => {
                        self.status = error;
                        self.update_fields(cx);
                    }
                    Ok(stored) => {
                        self.stored = stored;
                        self.refresh(cx);
                        if let Err(reason) = refreshed {
                            self.status = reason;
                        }
                    }
                }
                cx.invalidate();
            }
        }
    }

    fn window_closing(&mut self, cx: &mut Cx<Self>) {
        EDITORS.lock().unwrap_or_else(|e| e.into_inner()).windows.retain(|(_, window)| window.id() != cx.window_id());
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        let width = f32::from(cx.viewport_size().width) - 2. * m::WINDOW_INSET;
        let revision = self.revision;
        let browser = &self.browser;
        let mut header = div().w_full().flex().items_center().gap(px(m::SPACING)).child(div().flex_1().min_w_0().child(TextControl::new(cx, &self.filter)));
        if browser.categories.len() > 1 {
            let labels = browser.categories.iter().map(|(name, _)| name.clone().into()).collect();
            let menu = MenuField::new("rex-command-category", labels, self.category).name("Category").enabled(!self.busy);
            let room = menu.natural_width().min(width * 0.44);
            header = header.child(menu.width(room).on_change(cx.listener(move |v: &mut Self, index: &usize, cx| {
                if revision == v.revision && !v.busy && v.category != *index && *index < v.browser.categories.len() {
                    v.category = *index;
                    v.filter(None, false, cx);
                }
            })));
        }
        let list = ColumnListView::new(
            cx,
            "rex-commands",
            &self.list,
            vec![
                Column::new(browser.command.clone(), width * 0.48).no_sort(),
                Column::new(browser.shortcut.clone(), width * 0.28).no_sort(),
                Column::new(browser.source.clone(), (width * 0.24 - 24.).max(70.)).no_sort(),
            ],
            self.visible.len(),
            |v: &Self, cell, g| {
                let Some(row) = v.visible.get(cell.row).and_then(|i| v.rows.get(*i)) else { return };
                cell.text(
                    g,
                    match cell.column {
                        0 => row.title.clone(),
                        1 => row.sequence.clone(),
                        _ => row.source.clone(),
                    },
                );
            },
        )
        .empty_text(browser.empty.clone())
        .on_select(cx.listener(move |v: &mut Self, _, cx| {
            if revision == v.revision {
                v.choose(cx);
            }
        }))
        .on_open(cx.listener(move |v: &mut Self, row: &usize, cx| {
            if revision == v.revision && v.list.selected_row() == Some(*row) {
                v.activate(Tool::Run, cx);
            }
        }));
        let id = self.selected().map(|r| r.action.clone()).unwrap_or_default();
        let selected = self.list.selected_row();
        let label = |text: &String| {
            let text = olo_kit::words::of(text.clone());
            let measured = f32::from(style::text_width(text.clone(), style::PLAIN_SIZE, style::ui_font(FontWeight::NORMAL)));
            div().w(px(measured.ceil().min(width * 0.22))).child(StringView::new(text).cut(true).unlabelled())
        };
        let mut fields = div().flex().items_center().gap(px(m::SPACING));
        if self.kind == Browser::Shortcuts {
            fields = fields.child(label(&browser.shortcut)).child(div().flex_1().min_w_0().child(TextControl::new(cx, &self.shortcut)));
        }
        fields = fields.child(label(&browser.arguments)).child(div().flex_1().min_w_0().child(TextControl::new(cx, &self.args)));
        let mut toolbar = div().flex().items_center().gap(px(m::SPACING));
        let button_width = (width / self.kind.tools(browser).count().max(1) as f32 - m::SPACING).max(0.);
        let mut right = false;
        for (tool, label) in self.kind.tools(browser) {
            if !right && matches!(tool, Tool::Run | Tool::Save) {
                toolbar = toolbar.child(div().flex_1());
                right = true;
            }
            toolbar = toolbar.child(Button::new(tool.caption(label)).id(format!("rex-command-{}", tool.name())).enabled(self.enabled(tool)).min_width(0.).max_width(button_width).on_click(
                cx.listener(move |v: &mut Self, _, cx| {
                    if revision == v.revision && selected == v.list.selected_row() {
                        v.activate(tool, cx);
                    }
                }),
            ));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(m::WINDOW_INSET))
            .gap(px(m::SPACING))
            .capture_key_down(cx.listener(|v: &mut Self, e: &KeyDownEvent, cx| {
                if e.keystroke.composing || [&v.filter, &v.shortcut, &v.args].iter().any(|field| field.read(cx).is_composing()) {
                    return;
                }
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    cx.request_close();
                    return;
                }
                if v.kind != Browser::Shortcuts && e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() && (v.filter.is_focused(cx) || v.args.is_focused(cx)) {
                    cx.capture_press(e);
                    if !e.is_held {
                        v.activate(Tool::Run, cx);
                    }
                    return;
                }
                if !v.filter.is_focused(cx) || v.busy {
                    return;
                }
                let step = match e.keystroke.key.as_str() {
                    "up" | "down" if !e.keystroke.modifiers.modified() => Some(e.keystroke.key == "down"),
                    _ => ui::app().keymap.search_step(e, super::cmd_held(&e.keystroke), cx.physical_keycode()),
                };
                let Some(forward) = step else { return };
                cx.stop_propagation();
                if v.visible.is_empty() {
                    return;
                }
                let index = v.list.selected_row().map_or(0, |row| if forward { (row + 1).min(v.visible.len() - 1) } else { row.saturating_sub(1) });
                v.list.select_row(index);
                v.list.reveal(cx, index);
                v.choose(cx);
            }))
            .child(header)
            .child(div().min_h_0().flex_1().child(list))
            .child(StringView::new(id).bold(true).cut(true))
            .child(fields)
            .child(StringView::new(self.status.clone()).cut(true).dim(true))
            .children((!browser.tools.is_empty()).then_some(toolbar))
    }
}
