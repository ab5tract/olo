//! Optional setup from the alternate client's welcome window.
use super::*;
use olo_kit::{
    Cx,
    file_panel::{self, FilePanel, PanelResult},
    widgets::{CheckBox, Column, ColumnListView, ListModel, MenuField, TextView},
};
use std::sync::Mutex as Guard;

mod agent;
mod import;
pub(crate) use import::SOURCES;

pub(super) fn open() -> Result<(), String> {
    static IMPORT: Guard<Option<WindowHandle<Import>>> = Guard::new(None);
    show(&IMPORT, "Import Terminal Settings", |_| Import::new())
}

pub(super) fn agents() -> Result<(), String> {
    static AGENTS: Guard<Option<WindowHandle<Setup>>> = Guard::new(None);
    show(&AGENTS, "Set Up Coding Agents", Setup::new)
}

fn show<V: View>(slot: &Guard<Option<WindowHandle<V>>>, title: &'static str, build: impl FnOnce(&mut Cx<V>) -> V + Send + 'static) -> Result<(), String> {
    crate::alternate::profile().ok_or("Open setup in the OTalk Rex client.")?;
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(window) = slot.as_ref().filter(|window| window.is_open()) {
        window.with(|cx| cx.activate_window());
    } else {
        let options = WindowOptions::new(title, 548., 362.).min_size(344., 224.).floating().fits_content();
        *slot = Some(crate::ui::open_tool_window(options, build));
    }
    Ok(())
}

fn home() -> Result<PathBuf, String> {
    crate::hub::local_home().map(PathBuf::from).filter(|p| p.is_absolute()).ok_or_else(|| olo_kit::words::tr("Rex couldn’t find your home folder.").into())
}

enum ImportEvent {
    Chosen(Option<PathBuf>),
    Review(Result<Vec<import::Change>, String>),
    Written(Result<Value, String>),
}

struct Import {
    source: usize,
    list: ListModel,
    changes: Vec<import::Change>,
    replace: bool,
    busy: bool,
    applied: bool,
    name: String,
    status: String,
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) if text.is_empty() => olo_kit::words::tr("Default").into(),
        Value::String(text) => text.clone(),
        Value::Bool(on) => olo_kit::words::tr(if *on { "On" } else { "Off" }).into(),
        Value::Number(n) => n.as_f64().map_or_else(|| value.to_string(), |n| n.to_string()),
        _ => value.to_string(),
    }
}

impl Import {
    fn new() -> Self {
        Self {
            source: 0,
            list: ListModel::new(false),
            changes: vec![],
            replace: false,
            busy: false,
            applied: false,
            name: String::new(),
            status: olo_kit::words::tr("Choose a configuration file to review its appearance settings.").into(),
        }
    }

    fn choose(&mut self, cx: &mut Cx<Self>) {
        if self.busy || self.applied {
            return;
        }
        let Ok(home) = home() else {
            self.status = olo_kit::words::tr("Rex couldn’t find your home folder.").into();
            cx.invalidate();
            return;
        };
        self.busy = true;
        let target = cx.messenger();
        let source = import::SOURCES[self.source];
        let note = match source {
            "Alacritty" | "Herdr" => olo_kit::tr!("Choose a {} TOML file. Rex reads literal settings and skips commands.", source),
            "iTerm2" => olo_kit::words::tr("Choose an iTerm2 preferences plist. Rex reads literal settings and skips commands.").to_owned(),
            _ => olo_kit::tr!("Choose a {} configuration file. Rex reads literal settings and skips commands.", source),
        };
        file_panel::show("Choose Settings", FilePanel::open(home).message(note), move |answer| {
            let path = match answer.result {
                PanelResult::Chosen(path) => Some(path),
                PanelResult::Several(_) | PanelResult::Cancelled => None,
            };
            target.send(ImportEvent::Chosen(path));
        });
        cx.invalidate();
    }

    fn submit(&mut self, cx: &mut Cx<Self>) {
        let choices: Vec<_> = self.changes.iter().filter(|choice| choice.take).cloned().collect();
        if self.busy || choices.is_empty() {
            return;
        }
        let undo = self.applied;
        let send = cx.messenger();
        let edit = Box::new(move |model: &mut crate::settings::otalk::SettingsModel| import::apply(model, &choices, undo));
        match preferences::enqueue(
            edit,
            Box::new(move |result| {
                send.send(ImportEvent::Written(result));
            }),
        ) {
            Ok(()) => {
                self.status = olo_kit::words::tr("Saving preferences…").into();
                self.busy = true;
            }
            Err(problem) => self.status = olo_kit::words::of_said(&problem),
        }
        cx.invalidate();
    }

    fn toggle(&mut self, cx: &mut Cx<Self>) {
        if !self.busy
            && !self.applied
            && let Some(i) = self.list.selected_row()
            && let Some(row) = self.changes.get_mut(i)
        {
            row.take = !row.take;
            cx.invalidate();
        }
    }
}

impl View for Import {
    type Message = ImportEvent;

    fn message(&mut self, event: Self::Message, cx: &mut Cx<Self>) {
        self.busy = false;
        match event {
            ImportEvent::Chosen(None) => {}
            ImportEvent::Chosen(Some(path)) => {
                self.busy = true;
                self.changes.clear();
                self.replace = false;
                self.name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.status = olo_kit::words::tr("Reading settings…").into();
                let source = import::SOURCES[self.source];
                let send = cx.messenger();
                the_hub().rt.spawn_blocking(move || {
                    send.send(ImportEvent::Review(import::review(&path, source)));
                });
            }
            ImportEvent::Review(Ok(changes)) => {
                self.changes = changes;
                self.list.state_mut().selected.clear();
                if self.changes.is_empty() {
                    self.status = olo_kit::words::tr("This file has no supported settings that differ from Rex.").into();
                } else {
                    self.list.select_row(0);
                    self.list.reveal(cx, 0);
                    self.status = olo_kit::tr!("Review settings from “{}”.", self.name);
                }
            }
            ImportEvent::Written(Ok(_)) => {
                self.applied = !self.applied;
                self.status = olo_kit::words::tr(if self.applied { "Rex reloaded the selected preferences." } else { "Rex restored your earlier preferences." }).into();
            }
            ImportEvent::Review(Err(problem)) | ImportEvent::Written(Err(problem)) => self.status = olo_kit::words::of_said(&problem),
        }
        cx.invalidate();
    }

    fn command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        if command == "close" {
            cx.request_close();
            return true;
        }
        false
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        let editable = !self.busy && !self.applied;
        let width = (f32::from(cx.viewport_size().width) - 2. * m::WINDOW_INSET - widgets::SCROLL_BAR - m::TIGHT).max(1.);
        let take = Column::new("Use", width * 0.14).no_sort().fits_title();
        let rest = width - take.width;
        let setting = Column::new("Setting", rest * (36. / 86.)).no_sort().fits_title();
        let file = Column::new("File", (rest - setting.width) * 0.5).no_sort().fits_title();
        let rex = Column::new("Rex", rest - setting.width - file.width).no_sort().fits_title();
        let list = ColumnListView::new(cx, "rex-import", &self.list, vec![setting, rex, file, take], self.changes.len(), |v: &Self, cell, g| {
            let Some(row) = v.changes.get(cell.row) else { return };
            match cell.column {
                0 => cell.text(g, olo_kit::words::tr(row.setting.title)),
                1 => cell.text(g, &value_text(&row.before)),
                2 => cell.text(g, &value_text(&row.after)),
                _ => cell.text(g, olo_kit::words::tr(if row.take { "Yes" } else { "No" })),
            }
        })
        .empty_text("No changes to review.")
        .on_select(cx.listener(|_: &mut Self, _, cx| cx.invalidate()))
        .on_open(cx.listener(|view: &mut Self, _, cx| view.toggle(cx)));
        let source = MenuField::new("rex-import-source", import::SOURCES.iter().map(|&s| s.into()).collect(), self.source).name("Terminal").enabled(editable).on_change(cx.listener(
            |view: &mut Self, index: &usize, cx| {
                if *index < import::SOURCES.len() && view.source != *index {
                    *view = Self::new();
                    view.source = *index;
                    cx.invalidate();
                }
            },
        ));
        let selected = self.list.selected_row().and_then(|i| self.changes.get(i));
        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(m::WINDOW_INSET))
            .gap(px(m::SPACING))
            .bg(style::c(theme::palette().panel_background))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(m::SPACING))
                    .child(div().flex_1().min_w_0().child(source))
                    .child(Button::new("Choose File…").enabled(editable).on_click(cx.listener(|v: &mut Self, _, cx| v.choose(cx)))),
            )
            .child(StringView::new(self.status.clone()).wrap(true))
            .child(div().flex_1().min_h(px(widgets::list_height(2, m::LIST_ROW, true))).child(list));
        if !self.changes.is_empty() && !self.applied {
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(m::SPACING))
                    .child(CheckBox::new("Use this setting", selected.is_some_and(|row| row.take)).enabled(editable && selected.is_some()).on_toggle(cx.listener(|v: &mut Self, _, cx| v.toggle(cx))))
                    .child(CheckBox::new("Replace my choices", self.replace).enabled(editable && self.changes.iter().any(import::Change::conflict)).on_toggle(cx.listener(
                        |v: &mut Self, on: &bool, cx| {
                            v.replace = *on;
                            for row in v.changes.iter_mut().filter(|row| row.conflict()) {
                                row.take = *on;
                            }
                            cx.invalidate();
                        },
                    ))),
            );
        }
        body.child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(m::SPACING))
                .child(Button::new(if self.applied { "Close" } else { "Cancel" }).on_click(cx.listener(|_: &mut Self, _, cx| cx.request_close())))
                .child(
                    Button::new(if self.applied { "Undo Import" } else { "Import" })
                        .enabled(!self.busy && self.changes.iter().any(|row| row.take))
                        .on_click(cx.listener(|v: &mut Self, _, cx| v.submit(cx))),
                ),
        )
    }
}

enum AgentEvent {
    Detected(Vec<agent::Target>),
    Installed(Result<agent::Installation, String>),
    Removed(Result<(), String>),
}

struct Setup {
    preview: Child<TextView>,
    name_sessions: bool,
    targets: Vec<agent::Target>,
    selected: usize,
    installed: Option<agent::Installation>,
    busy: bool,
    status: String,
}

impl Setup {
    fn new(cx: &mut Cx<Self>) -> Self {
        let mut setup = Self {
            preview: widgets::text_view(cx, |view| view.wrap(true).with_text(agent::SKILL, None)),
            name_sessions: false,
            targets: vec![],
            selected: 0,
            installed: None,
            busy: false,
            status: String::new(),
        };
        setup.scan(cx);
        setup
    }

    fn scan(&mut self, cx: &mut Cx<Self>) {
        let Ok(home) = home() else {
            self.status = olo_kit::words::tr("Rex couldn’t find your home folder.").into();
            return;
        };
        self.busy = true;
        self.status = olo_kit::words::tr("Looking for coding agent folders…").into();
        let send = cx.messenger();
        the_hub().rt.spawn_blocking(move || {
            let directory = |name| std::env::var_os(name).filter(|s| !s.is_empty()).map(PathBuf::from);
            let opencode = directory("OPENCODE_CONFIG_DIR").or_else(|| directory("XDG_CONFIG_HOME").filter(|p| p.is_absolute()).map(|p| p.join("opencode")));
            send.send(AgentEvent::Detected(agent::detect(&home, directory("CLAUDE_CONFIG_DIR"), directory("CODEX_HOME"), opencode)));
        });
        cx.invalidate();
    }

    fn explain(&mut self, cx: &mut Cx<Self>) {
        let target = self.targets.get(self.selected);
        let names = target.is_some_and(|t| t.names(self.name_sessions));
        self.preview.update(cx, |view, cx| view.set_text(agent::instructions(names), None, cx));
        self.status = match target {
            None => olo_kit::words::tr("Rex found no Claude Code, Codex, Antigravity, OpenCode or Pi folder.").into(),
            Some(target) if target.installed_names.is_some() => olo_kit::words::tr("The skill is installed. The next agent session can use it.").into(),
            Some(target) if !target.available => olo_kit::words::tr("This folder is already in use or linked. Rex will leave it alone.").into(),
            Some(_) => olo_kit::words::tr("Review the skill below. Setup grants no access and starts no agent.").into(),
        };
    }

    fn commit(&mut self, cx: &mut Cx<Self>) {
        if self.busy {
            return;
        }
        let Some(target) = self.targets.get(self.selected).filter(|t| t.available).cloned() else { return };
        let installed = self.installed.clone();
        let name_sessions = self.name_sessions;
        let send = cx.messenger();
        self.busy = true;
        self.status = olo_kit::words::tr(if installed.is_some() { "Removing the skill…" } else { "Installing the skill…" }).into();
        the_hub().rt.spawn_blocking(move || {
            send.send(if let Some(installed) = installed { AgentEvent::Removed(installed.undo()) } else { AgentEvent::Installed(target.install(name_sessions)) });
        });
        cx.invalidate();
    }
}

impl View for Setup {
    type Message = AgentEvent;

    fn message(&mut self, event: Self::Message, cx: &mut Cx<Self>) {
        self.busy = false;
        match event {
            AgentEvent::Detected(targets) => {
                self.targets = targets;
                self.selected = 0;
                self.explain(cx);
            }
            AgentEvent::Installed(Ok(installation)) => {
                self.status = olo_kit::words::tr("The skill is installed. The next agent session can use it.").into();
                self.installed = Some(installation);
            }
            AgentEvent::Removed(Ok(())) => {
                self.status = olo_kit::words::tr("Rex removed the skill.").into();
                self.installed = None;
            }
            AgentEvent::Installed(Err(problem)) | AgentEvent::Removed(Err(problem)) => self.status = olo_kit::words::of_said(&problem),
        }
        cx.invalidate();
    }

    fn command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        if command == "close" {
            cx.request_close();
            return true;
        }
        false
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        let editable = self.installed.is_none() && !self.busy;
        let target = self.targets.get(self.selected);
        let mut body = div().size_full().flex().flex_col().p(px(m::WINDOW_INSET)).gap(px(m::SPACING)).bg(style::c(theme::palette().panel_background));
        if let Some(target) = target {
            let labels = self.targets.iter().map(|t| t.name.clone().into()).collect();
            body = body
                .child(MenuField::new("rex-agent-setup", labels, self.selected).label("Install for").enabled(editable).on_change(cx.listener(|v: &mut Self, index: &usize, cx| {
                    if v.busy || v.installed.is_some() || *index >= v.targets.len() {
                        return;
                    }
                    v.selected = *index;
                    v.explain(cx);
                    cx.invalidate();
                })))
                .child(StringView::new(target.folder.join("SKILL.md").display().to_string()).wrap(true))
                .child(CheckBox::new("Ask agents to name new sessions", target.names(self.name_sessions)).wrap().enabled(editable && target.available).on_toggle(cx.listener(
                    |v: &mut Self, _, cx| {
                        if v.busy || v.installed.is_some() || !v.targets.get(v.selected).is_some_and(|t| t.available) {
                            return;
                        }
                        v.name_sessions = !v.name_sessions;
                        v.explain(cx);
                        cx.invalidate();
                    },
                )));
        }
        let preview = div().min_h(px(3. * TextView::line_height() + 2. * TextView::MARGINS.1)).flex_1().child(&self.preview);
        body = body.child(StringView::new(self.status.clone()).wrap(true)).child(preview);
        let cancel = Button::new(if self.installed.is_some() { "Close" } else { "Cancel" }).on_click(cx.listener(|_: &mut Self, _, cx| cx.request_close()));
        let apply = Button::new(if self.installed.is_some() { "Undo Setup" } else { "Install Skill" })
            .enabled(!self.busy && target.is_some_and(|t| t.available))
            .on_click(cx.listener(|v: &mut Self, _, cx| v.commit(cx)));
        let mut buttons = div().flex().flex_shrink_0().items_center().gap(px(m::SPACING));
        if editable {
            let scan = Button::new("Scan Again").on_click(cx.listener(|v: &mut Self, _, cx| v.scan(cx)));
            let width = f32::from(cx.viewport_size().width) - 2. * m::WINDOW_INSET;
            if scan.natural_width() + cancel.natural_width() + apply.natural_width() + 3. * m::SPACING > width {
                body = body.child(div().flex().flex_shrink_0().child(scan));
            } else {
                buttons = buttons.child(scan);
            }
        }
        body.child(buttons.child(div().flex_1()).child(cancel).child(apply))
    }
}
