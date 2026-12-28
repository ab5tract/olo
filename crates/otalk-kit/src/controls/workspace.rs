//! Bind the evaluated OTalk controls to a live workspace. A view owns
//! presentation and commands. Its provider owns identities, terminal
//! contents, connection lifetimes and every request for permission.

use super::{Node, Props};
use olo_rex::{
    CommandBrowser, CommandPage, MenuEntry, MenuRole, PaneControl, StatusParts, TerminalLayout, WorkspaceArea, WorkspaceKey, WorkspaceMenu,
    navigation_rail::{NavigationAction, NavigationItem, NavigationList, Navigator},
    preferences::{Book, Editor, Item, ReportBook, ReportPage, Section},
};

pub(super) struct Description {
    pub layout: TerminalLayout,
    keys: Vec<WorkspaceKey>,
    commands: CommandBrowser,
    preferences: Book,
    report: Option<ReportBook>,
}

fn children<'a>(node: &'a Node, allowed: &[&str]) -> Result<&'a [Node], String> {
    for n in &node.children {
        if !allowed.contains(&n.kind.as_str()) || !n.callbacks.is_empty() || n.flag("away") || n.flag("disabled") {
            return Err(format!("Check {} inside {}. Leave out a choice to hide it.", n.kind, node.kind));
        }
    }
    Ok(&node.children)
}

fn optional<'a>(n: &'a Node, kind: &str) -> Result<Option<&'a Node>, String> {
    let mut found = n.children.iter().filter(|c| c.kind == kind);
    let first = found.next();
    if found.next().is_some() {
        return Err(format!("Use at most one {kind} in {}.", n.kind));
    }
    Ok(first)
}

fn one<'a>(n: &'a Node, kind: &str) -> Result<&'a Node, String> {
    optional(n, kind)?.ok_or_else(|| format!("Add a {kind} to {}.", n.kind))
}

fn text(n: &Node, prop: &str) -> String {
    n.string(prop).to_owned()
}

fn navigator(n: &Node) -> Result<Navigator, String> {
    let mut items = Vec::new();
    for entry in children(n, &["NavigationItem"])? {
        children(entry, &["HostTree", "ActivityList", "NavigationAction"])?;
        let (list, options) = match (optional(entry, "HostTree")?, optional(entry, "ActivityList")?) {
            (Some(tree), None) => (NavigationList::HostTree, tree),
            (None, Some(activity)) => (NavigationList::ActivityList, activity),
            _ => return Err("Give each navigation item one list.".into()),
        };
        let action = optional(entry, "NavigationAction")?.map(|a| NavigationAction::new(a.string("label"), a.string("command")).ok_or("Check the navigation action.")).transpose()?;
        let item = NavigationItem::new(entry.string("label"), entry.string("key"), entry.string("icon"), list, action).ok_or("Check the label and action for each list.")?;
        let rows = options.props.get("preview_rows").map_or(Some(0), |v| v.as_i64());
        let item = rows.and_then(|count| item.with_preview_rows(count)).ok_or("Choose 0 to 6 panes for the preview.")?;
        items.push(item.with_minimap(options.flag("minimap")));
    }
    let mode = match n.string("mode") {
        "" => "restore",
        mode => mode,
    };
    Navigator::new(mode, items).ok_or_else(|| "Check the navigator mode and its list names.".into())
}

fn area(n: &Node) -> Result<WorkspaceArea, String> {
    let mut parts = vec![];
    for c in children(n, &["TabStrip", "Breadcrumbs", "FindBar", "PaneGrid"])? {
        let on = |p| !c.props.contains_key(p) || c.flag(p);
        parts.push(match c.kind.as_str() {
            "TabStrip" => PaneControl::TabStrip {
                new_tab: on("new_tab"),
                child_tabs: on("child_tabs"),
                icons: on("icons"),
                orientation: match c.string("orientation") {
                    "" => "preference",
                    value => value,
                }
                .to_owned(),
            },
            "Breadcrumbs" => PaneControl::Breadcrumbs,
            "FindBar" => PaneControl::FindBar,
            "PaneGrid" => PaneControl::PaneGrid {
                corner: text(c, "corner"),
                taskbar: c.props.get("taskbar").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect(),
                actions: c.props.get("actions").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect(),
                empty: match c.string("empty") {
                    "" => "none",
                    value => value,
                }
                .to_owned(),
            },
            _ => unreachable!(),
        });
    }
    let grid = one(n, "PaneGrid")?;
    let thickness = grid.props.get("cursor_thickness").map(|v| v.as_f64().ok_or("Use a number for cursor thickness.")).transpose()?;
    WorkspaceArea::new(parts)?.with_cursor(thickness, grid.flag("cursor_rounded"), grid.flag("cursor_glide"))
}

fn status(n: &Node) -> Result<StatusParts, String> {
    let entries = children(n, &["StatusItem"])?;
    StatusParts::new(entries.iter().map(|c| (text(c, "kind"), text(c, "name"), !c.props.contains_key("detail") || c.flag("detail"))))
}

fn menu(n: &Node) -> Result<WorkspaceMenu, String> {
    let role = if n.string("id") == "app" { MenuRole::Application } else { MenuRole::Standard };
    let items = children(n, &["CommandItem", "CommandList", "Line"])?
        .iter()
        .map(|c| match c.kind.as_str() {
            "CommandItem" => MenuEntry::Item { label: text(c, "label"), command: text(c, "command") },
            "CommandList" => MenuEntry::List(text(c, "source")),
            _ => MenuEntry::Separator,
        })
        .collect();
    Ok(WorkspaceMenu { title: text(n, "title"), role, items })
}

// The browser receives owned strings, so the kit cannot tell its
// captions from the IDs, filters and search aliases beside them.
fn caption(n: &Node, prop: &str) -> String {
    olo_kit::words::of_text(n.string(prop)).to_string()
}

fn command_page(n: &Node, depth: usize) -> Result<CommandPage, String> {
    if depth > 6 {
        return Err("Use at most six levels of command pages.".into());
    }
    let list = |key: &str| n.props.get(key).and_then(|v| v.as_array()).into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect();
    let mut page = CommandPage {
        id: text(n, "id"),
        title: caption(n, "title"),
        groups: list("groups"),
        keywords: list("keywords"),
        hint: caption(n, "hint"),
        empty: caption(n, "empty"),
        query: text(n, "query"),
        ..Default::default()
    };
    for child in children(n, &["CommandPage", "CommandItem"])? {
        if child.kind == "CommandPage" {
            page.children.push(command_page(child, depth + 1)?);
        } else {
            page.commands.push((text(child, "label"), text(child, "command")));
        }
    }
    Ok(page)
}

fn browser(n: &Node) -> Result<CommandBrowser, String> {
    let mut commands = CommandBrowser {
        title: caption(n, "title"),
        palette: caption(n, "palette"),
        hint: caption(n, "hint"),
        command: caption(n, "command"),
        shortcut: caption(n, "shortcut"),
        source: caption(n, "source"),
        arguments: caption(n, "arguments"),
        empty: caption(n, "empty"),
        ..Default::default()
    };
    for c in children(n, &["CommandCategory", "CommandTool", "CommandPage"])? {
        match c.kind.as_str() {
            "CommandPage" => commands.pages.push(command_page(c, 1)?),
            "CommandCategory" => commands.categories.push((caption(c, "label"), text(c, "filter"))),
            _ => commands.tools.push((text(c, "label"), text(c, "action"))),
        }
    }
    commands.validate_pages()?;
    Ok(commands)
}

fn report(n: &Node) -> Result<ReportBook, String> {
    let mut pages = Vec::new();
    for page in children(n, &["ReportPage"])? {
        let mut fields = Vec::new();
        for field in children(page, &["ReportValue"])? {
            children(field, &[])?;
            fields.push((text(field, "source"), text(field, "label")));
        }
        pages.push(ReportPage { title: text(page, "title"), fields });
    }
    ReportBook::new(pages)
}

fn preferences(n: &Node) -> Result<Book, String> {
    let mut sections = vec![];
    for section in children(n, &["PreferenceSection"])? {
        let mut items = vec![];
        for item in children(section, &["PreferenceItem"])? {
            items.push(Item {
                id: text(item, "setting"),
                label: text(item, "label"),
                editor: Editor::try_from(item.string("editor"))?,
                keywords: text(item, "keywords"),
                detail: text(item, "detail"),
            });
        }
        sections.push(Section { id: text(section, "id"), title: text(section, "title"), category: text(section, "category"), items });
    }
    let book = Book { title: text(n, "title"), search: text(n, "search"), sections };
    book.validate()?;
    Ok(book)
}

// No native surface, input field or ambient gesture can be nested in a
// pane. A sheet still needs a click on its own provider-labelled button.
fn pane_child(n: &Node) -> bool {
    if n.props.contains_key("context") || n.props.contains_key("drag") {
        return false;
    }
    match n.kind.as_str() {
        "Button" => n.children.is_empty() && n.callbacks.keys().all(|name| name == "press"),
        "TerminalTool" => {
            n.children.is_empty()
                && n.callbacks.is_empty()
                && n.string("data").is_empty()
                && olo_rex::TerminalSheet::named(n.string("sheet"))
                    .is_some_and(|sheet| !matches!(sheet, olo_rex::TerminalSheet::QuickApply | olo_rex::TerminalSheet::QuickShortcut | olo_rex::TerminalSheet::Host(..)))
        }
        "Icon" => {
            let name = n.string("icon");
            n.children.is_empty() && n.callbacks.is_empty() && !name.is_empty() && !name.contains('/') && !name.contains("..")
        }
        "Text" | "Line" | "Bar" | "Space" => n.children.is_empty() && n.callbacks.is_empty(),
        "Panel" | "Row" | "Column" | "Section" | "Toolbar" | "ActionBar" => n.callbacks.is_empty() && n.children.iter().all(pane_child),
        _ => false,
    }
}

impl Description {
    pub(super) fn read(n: &Node) -> Result<Self, String> {
        children(n, &["Navigator", "WorkspaceArea", "StatusLine", "AppMenu", "KeyBindings", "CommandBrowser", "PreferenceBook", "ReportBook", "PaneContent"])?;
        if let Some(content) = optional(n, "PaneContent")? {
            children(content, &["Panel"])?;
            if content.string("slot") != "setup" || !pane_child(one(content, "Panel")?) {
                return Err("Use a display panel with buttons or terminal sheets in the setup pane.".into());
            }
        }
        let layout = TerminalLayout {
            resume: text(n, "resume"),
            navigator: optional(n, "Navigator")?.map(navigator).transpose()?,
            panes: area(one(n, "WorkspaceArea")?)?,
            status: optional(n, "StatusLine")?.map(status).transpose()?,
            menus: n.children.iter().filter(|c| c.kind == "AppMenu").map(menu).collect::<Result<_, _>>()?,
        };
        let keys = children(one(n, "KeyBindings")?, &["KeyBinding"])?
            .iter()
            .map(|c| WorkspaceKey { action: text(c, "action"), keys: text(c, "keys"), mode: text(c, "mode"), args: text(c, "args"), profile: text(c, "profile"), platform: text(c, "platform") })
            .collect();
        let report = optional(n, "ReportBook")?.map(report).transpose()?;
        Ok(Self { layout, keys, report, commands: optional(n, "CommandBrowser")?.map(browser).transpose()?.unwrap_or_default(), preferences: preferences(one(n, "PreferenceBook")?)? })
    }

    pub(super) fn install(self) -> Result<TerminalLayout, String> {
        olo_rex::set_workspace_keys(self.keys)?;
        olo_rex::preferences::install(Ok(self.preferences))?;
        olo_rex::set_command_browser(self.commands);
        ReportBook::install(self.report);
        Ok(self.layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use otalk_package::Package;

    fn evaluated() -> Node {
        let package = Package::open(std::path::Path::new("../../data/otalk/apps/rex")).unwrap();
        let program = package.effective(&[]).unwrap().compile(&[]).unwrap();
        let mut vm = otalk_runtime::Runtime::new(std::sync::Arc::new(program)).unwrap();
        vm.open().unwrap();
        vm.advance(0).unwrap();
        let tree = vm.render(1080., 700.).unwrap();
        let layout = tree.walk().find(|c| c.kind == "TerminalLayout").unwrap();
        layout.clone()
    }

    #[test]
    fn shipped_workspace_declares_every_preference_and_command_surface() {
        let description = Description::read(&evaluated()).unwrap();
        let sections = &description.preferences.sections;
        assert_eq!(sections.iter().map(|s| s.items.len()).sum::<usize>(), 88);
        let fonts = sections.iter().find(|s| s.id == "prefs-terminal").unwrap();
        assert_eq!(fonts.category, "Terminal");
        let size = fonts.items.iter().find(|item| item.id == "client.setting.terminal.typography.size").unwrap();
        assert!(size.keywords.contains("zoom"));
        let remote = sections.iter().find(|s| s.id == "prefs-remote").unwrap();
        assert!(remote.items.iter().any(|item| !item.detail.is_empty()));
        assert_eq!(description.layout.menus.len(), 8);
        assert_eq!(description.keys.iter().filter(|k| k.platform.is_empty()).count(), 35);
        let extras = description.keys.iter().filter(|k| k.platform == "mac").collect::<Vec<_>>();
        assert_eq!(extras.len(), 41);
        assert!(extras.iter().any(|k| k.action == "client.find.previous" && k.keys == "shift+cmd+g" && k.profile == "rex.find-previous"));
        assert!(extras.iter().any(|k| k.action == "pane.copy_mode.enter" && k.keys == "shift+cmd+c" && k.profile == "rex.copy-mode"));
        assert!(!extras.iter().any(|k| k.action == "pane.go_to_directory" && k.keys == "shift+cmd+g"));
        assert_eq!(description.commands.categories.len(), 9);
        let root = &description.commands.pages;
        let workspace = root.iter().find(|p| p.id == "workspaces").unwrap();
        assert_eq!(workspace.children.len(), 2);
        assert!(workspace.children.iter().any(|p| p.groups.iter().any(|g| g == "Session")));
        let host = root.iter().find(|p| p.id == "connections").unwrap();
        let forwards = host.children.iter().find(|p| p.id == "forwards").unwrap();
        assert_eq!(forwards.commands[0].1, "client.host.forward_port");
        assert_eq!(forwards.commands[1].1, "client.host.close_port_forward");
        assert!(description.layout.navigator.is_some() && description.layout.status.is_some());
    }

    #[test]
    fn quick_terminal_keys_appear_only_for_the_desktop_profile_and_leave_a_pending_layout_alone() {
        use otalk_runtime::Runtime;
        use serde_json::json;
        fn get(vm: &mut Runtime, id: &str) -> Node {
            vm.render(346., 220.).unwrap().walk().find(|n| n.key == id).unwrap().clone()
        }
        fn send(vm: &mut Runtime, id: &str, value: serde_json::Value) {
            let callback = get(vm, id).callbacks["change"];
            vm.invoke(callback, &[value]).unwrap();
        }
        let package = Package::open(std::path::Path::new("../../data/otalk/apps/rex")).unwrap();
        let mut vm = Runtime::new(std::sync::Arc::new(package.effective(&[]).unwrap().compile(&[]).unwrap())).unwrap();
        vm.open().unwrap();
        vm.advance(0).unwrap();
        let saved = json!({"display":"Active","edge":"Top","sizing":"Medium","width":70,"height":50,"colors":"Inherit","controls":"Always","hide":false});
        send(&mut vm, "workspace", format!("quick:{saved}").into());
        send(&mut vm, "workspace", "quick-open".into());
        send(&mut vm, "quick-edge", 1.into());
        let pending = get(&mut vm, "quick-apply").string("data").to_owned();
        assert_eq!(get(&mut vm, "quick-page").props["options"].as_array().unwrap().len(), 4);
        send(&mut vm, "workspace", "quick-key:".into());
        assert_eq!(get(&mut vm, "quick-page").props["options"][4], "Shortcut");
        send(&mut vm, "quick-page", 4.into());
        assert_eq!(get(&mut vm, "quick-unbound").string("content"), "Not assigned");
        let open = get(&mut vm, "quick-key-edit");
        assert_eq!(open.string("sheet"), "quick-shortcut");
        assert!(open.callbacks.is_empty() && open.string("data").is_empty());
        send(&mut vm, "workspace", "quick-key-unavailable".into());
        let preview = vm.render(346., 220.).unwrap();
        assert!(preview.walk().any(|n| n.key == "quick-blocked") && !preview.walk().any(|n| n.key == "quick-unbound"));
        send(&mut vm, "workspace", "quick-key:⌃F12".into());
        assert_eq!(get(&mut vm, "quick-key").string("content"), "⌃F12");
        for (width, height) in [(1280., 800.), (346., 220.)] {
            let tree = vm.render(width, height).unwrap();
            assert_eq!(tree.walk().filter(|c| c.kind == "TerminalLayout").count(), 1);
            assert_eq!(tree.walk().filter(|n| n.string("command") == "client.quick_terminal.toggle").count(), 1);
        }
        send(&mut vm, "workspace", "quick-key-off".into());
        assert_eq!(get(&mut vm, "quick-page").props["options"].as_array().unwrap().len(), 4);
        assert!(!vm.last_view().walk().any(|n| n.key == "quick-key-edit"));
        assert_eq!(get(&mut vm, "quick-apply").string("data"), pending);
        assert_eq!(vm.state()["quickSaved"], saved);
    }

    #[test]
    fn quick_terminal_editor_keeps_a_draft_separate_from_other_window_changes() {
        use otalk_runtime::Runtime;
        use serde_json::{Value, json};

        fn node(vm: &mut Runtime, key: &str) -> Node {
            vm.render(346., 220.).unwrap().walk().find(|n| n.key == key).unwrap().clone()
        }

        fn change(vm: &mut Runtime, key: &str, value: Value) {
            let callback = node(vm, key).callbacks["change"];
            vm.invoke(callback, &[value]).unwrap();
        }

        let package = Package::open(std::path::Path::new("../../data/otalk/apps/rex")).unwrap();
        let mut vm = Runtime::new(std::sync::Arc::new(package.effective(&[]).unwrap().compile(&[]).unwrap())).unwrap();
        vm.open().unwrap();
        vm.advance(0).unwrap();
        let mut saved = json!({"display":"Active","edge":"Top","sizing":"Medium","width":70,"height":50,"colors":"Inherit","controls":"Always","hide":false});
        change(&mut vm, "workspace", format!("quick:{saved}").into());
        change(&mut vm, "workspace", "quick-open".into());
        assert!(node(&mut vm, "quick-apply").flag("disabled"));
        change(&mut vm, "quick-display", 1.into());
        change(&mut vm, "quick-edge", 3.into());
        change(&mut vm, "quick-page", 1.into());
        change(&mut vm, "quick-size", 3.into());
        change(&mut vm, "quick-width", 64.into());
        change(&mut vm, "quick-height", 40.into());
        change(&mut vm, "quick-page", 3.into());
        change(&mut vm, "quick-blur", true.into());
        let tool = node(&mut vm, "quick-apply");
        assert_eq!(tool.string("sheet"), "quick-apply");
        assert!(tool.callbacks.is_empty() && !tool.flag("disabled"));
        let request: Value = serde_json::from_str(tool.string("data")).unwrap();
        assert_eq!(request["before"], saved);
        assert_eq!(request["after"], json!({"display":"Pointer","edge":"Right","sizing":"Percent","width":64,"height":40,"colors":"Inherit","controls":"Always","hide":true}));
        saved["edge"] = "Left".into();
        change(&mut vm, "workspace", format!("quick:{saved}").into());
        assert!(node(&mut vm, "quick-apply").flag("disabled"));
        assert_eq!(vm.state()["quickDraft"]["edge"], "Right");
        let restore = node(&mut vm, "quick-revert").callbacks["press"];
        vm.invoke(restore, &[]).unwrap();
        assert!(node(&mut vm, "quick-apply").flag("disabled"));
        assert_eq!(vm.state()["quickDraft"], saved);
        change(&mut vm, "quick-blur", true.into());
        saved["hide"] = true.into();
        change(&mut vm, "workspace", format!("quick:{saved}").into());
        assert!(!node(&mut vm, "quick-done").flag("disabled"));
        assert_eq!(vm.state()["quickBase"], saved);
    }

    #[test]
    fn moving_the_minimized_panes_only_accepts_a_known_corner() {
        let package = Package::open(std::path::Path::new("../../data/otalk/apps/rex")).unwrap();
        let program = package.effective(&[]).unwrap().compile(&[]).unwrap();
        let mut vm = otalk_runtime::Runtime::new(std::sync::Arc::new(program)).unwrap();
        vm.open().unwrap();
        vm.advance(0).unwrap();
        for (event, expected) in [("", "bottom_right"), ("floats:top_left", "top_left"), ("floats:unknown", "top_left"), ("floats:bottom_left", "bottom_left")] {
            if !event.is_empty() {
                let change = vm.last_view().walk().find(|n| n.kind == "TerminalLayout").unwrap().callbacks["change"];
                vm.invoke(change, &[event.into()]).unwrap();
            }
            let tree = vm.render(720., 560.).unwrap();
            assert_eq!(tree.walk().find(|n| n.kind == "PaneGrid").unwrap().string("corner"), expected);
        }
    }

    #[test]
    fn the_same_setup_actions_move_into_the_active_pane_and_reflow() {
        use otalk_runtime::Runtime;

        fn send(vm: &mut Runtime, event: &str) {
            let id = vm.last_view().walk().find(|n| n.kind == "TerminalLayout").unwrap().callbacks["change"];
            vm.invoke(id, &[event.into()]).unwrap();
        }

        let package = Package::open(std::path::Path::new("../../data/otalk/apps/rex")).unwrap();
        let program = package.effective(&[]).unwrap().compile(&[]).unwrap();
        let mut vm = Runtime::new(std::sync::Arc::new(program)).unwrap();
        vm.open().unwrap();
        vm.advance(0).unwrap();
        vm.render(1080., 700.).unwrap();
        send(&mut vm, "setup:welcome");
        let inline = vm.render(1080., 700.).unwrap();
        assert_eq!(inline.walk().filter(|n| n.key == "advance").count(), 1);
        assert!(!inline.walk().any(|n| n.kind == "PaneContent"));
        send(&mut vm, "pane:setup");
        for (w, h, progress) in [(1080., 700., true), (346., 220., false), (1080., 700., true)] {
            let tree = vm.render(w, h).unwrap();
            let workspace = tree.walk().find(|n| n.kind == "TerminalLayout").unwrap();
            assert_eq!(Description::read(workspace).unwrap().layout.resume, "welcome");
            assert_eq!(one(workspace, "PaneContent").unwrap().string("slot"), "setup");
            assert_eq!(tree.walk().filter(|n| n.key == "step").count(), 1);
            assert_eq!(tree.walk().filter(|n| n.key == "advance").count(), 1);
            let picture = tree.walk().find(|n| n.key == "setup-rex").unwrap();
            assert_eq!(picture.string("icon"), "rex");
            assert_eq!(picture.number("size"), Some(if progress { 48. } else { 24. }));
            assert!(picture.callbacks.is_empty());
            assert_eq!(tree.walk().any(|n| n.key == "setup-progress"), progress);
        }
        let next = vm.last_view().walk().find(|n| n.key == "advance").unwrap().callbacks["press"];
        vm.invoke(next, &[]).unwrap();
        let tree = vm.render(1080., 700.).unwrap();
        let workspace = tree.walk().find(|n| n.kind == "TerminalLayout").unwrap();
        assert_eq!(Description::read(workspace).unwrap().layout.resume, "styling");
        assert_eq!(tree.walk().find(|n| n.key == "setup-progress").unwrap().string("name"), "2 / 6");
        assert!(tree.walk().any(|n| n.key == "setup-appearance"));
        send(&mut vm, "pane:");
        let inline = vm.render(1080., 700.).unwrap();
        assert!(!inline.walk().any(|n| n.kind == "PaneContent" || n.key == "setup-progress"));
        assert_eq!(inline.walk().filter(|n| n.key == "setup-appearance").count(), 1);
    }

    #[test]
    fn setup_samples_follow_the_active_page_and_do_not_choose_any_tool() {
        use otalk_runtime::Runtime;

        fn send(vm: &mut Runtime, event: &str) {
            let id = vm.last_view().walk().find(|n| n.kind == "TerminalLayout").unwrap().callbacks["change"];
            vm.invoke(id, &[event.into()]).unwrap();
            vm.render(1080., 700.).unwrap();
        }

        let package = Package::open(std::path::Path::new("../../data/otalk/apps/rex")).unwrap();
        let program = package.effective(&[]).unwrap().compile(&[]).unwrap();
        let mut vm = Runtime::new(std::sync::Arc::new(program)).unwrap();
        vm.open().unwrap();
        vm.advance(0).unwrap();
        vm.render(1080., 700.).unwrap();
        send(&mut vm, "setup:styling");
        send(&mut vm, r##"setup-ink:{"lightInk":"#112233","lightPaper":"#f3f5f7","darkInk":"#ffffff","darkPaper":"#182231"}"##);
        let light = vm.last_view().walk().find(|n| n.key == "setup-light-sample").unwrap();
        assert!(light.string("color").starts_with("#112233") && light.callbacks.is_empty());
        send(&mut vm, "pane:setup");
        let layout = vm.last_view().walk().find(|n| n.kind == "TerminalLayout").unwrap();
        assert_eq!(Description::read(layout).unwrap().layout.resume, "styling");
        let dark = vm.last_view().walk().find(|n| n.key == "setup-dark-sample").unwrap();
        assert!(dark.string("fill").starts_with("#182231") && dark.callbacks.is_empty());
        send(&mut vm, "setup:finish");
        send(&mut vm, r#"setup-keys:{"palette":"Ctrl+F7","newWindow":"Ctrl+F8"}"#);
        assert!(!vm.last_view().walk().any(|n| n.key == "setup-dark-sample"));
        send(&mut vm, r#"setup-keys:{"palette":"Ctrl+F9","newWindow":""}"#);
        assert!(!vm.last_view().walk().any(|n| n.key == "setup-window-title"));
        let hint = vm.last_view().walk().find(|n| n.key == "setup-palette-chord").unwrap();
        assert_eq!(hint.string("content"), "Ctrl+F9");
        assert!(hint.callbacks.is_empty());
        for (w, h, example) in [(346., 220., false), (1080., 700., true)] {
            let tree = vm.render(w, h).unwrap();
            let layout = tree.walk().find(|n| n.kind == "TerminalLayout").unwrap();
            assert_eq!(Description::read(layout).unwrap().layout.resume, "finish");
            assert_eq!(tree.walk().any(|n| n.key == "setup-palette-chord"), example);
            assert_eq!(tree.walk().filter(|n| n.kind == "TerminalTool").map(|n| n.string("sheet")).collect::<Vec<_>>(), ["shortcuts"]);
        }
        send(&mut vm, "setup:welcome");
        send(&mut vm, r#"setup-keys:{"palette":"late","newWindow":""}"#);
        send(&mut vm, "setup:finish");
        assert!(!vm.last_view().walk().any(|n| n.key == "setup-palette-chord"));
    }

    #[test]
    fn setup_icons_are_pictures_without_handlers() {
        let mut icon = Node { kind: "Icon".into(), ..Default::default() };
        icon.props.insert("icon".into(), "rex".into());
        assert!(pane_child(&icon));
        for callback in ["press", "context", "drag", "drop"] {
            let mut interactive = icon.clone();
            interactive.callbacks.insert(callback.into(), 1);
            assert!(!pane_child(&interactive), "{callback}");
        }
        let mut path = icon.clone();
        path.props.insert("icon".into(), "../rex.svg".into());
        assert!(!pane_child(&path));
        icon.children.push(Node { kind: "Button".into(), ..Default::default() });
        assert!(!pane_child(&icon));
    }

    #[test]
    fn a_pane_cannot_nest_native_surfaces_or_capture_other_controls() {
        let mut layout = evaluated();
        let mut content = Node { kind: "PaneContent".into(), ..Default::default() };
        content.props.insert("slot".into(), "setup".into());
        content.children.push(Node { kind: "Panel".into(), ..Default::default() });
        layout.children.push(content.clone());
        assert!(Description::read(&layout).is_ok());
        layout.children.push(content);
        assert!(Description::read(&layout).is_err());
        layout.children.pop();
        for kind in ["TerminalLayout", "FolderView", "Field", "CapturePreview", "PaneContent", "ThemeTool"] {
            let mut tree = layout.clone();
            tree.children.last_mut().unwrap().children[0].children.push(Node { kind: kind.into(), ..Default::default() });
            assert!(Description::read(&tree).is_err(), "{kind}");
        }
        let mut tool = Node { kind: "TerminalTool".into(), ..Default::default() };
        tool.props.insert("sheet".into(), "quick-apply".into());
        layout.children.last_mut().unwrap().children[0].children.push(tool);
        assert!(Description::read(&layout).is_err());
        let panel = &mut layout.children.last_mut().unwrap().children[0];
        panel.children.clear();
        panel.callbacks.insert("press".into(), 1);
        assert!(Description::read(&layout).is_err());
    }

    #[test]
    fn setup_reopens_the_saved_page_and_never_launches_a_sheet_from_a_step_event() {
        use otalk_runtime::Runtime;

        fn render(vm: &mut Runtime, step: &str, sheets: &[&str]) -> String {
            let tree = vm.render(1080., 700.).unwrap();
            let layout = tree.walk().find(|n| n.kind == "TerminalLayout").unwrap();
            assert_eq!(layout.string("setup"), step);
            let tools = tree
                .walk()
                .filter(|n| n.kind == "TerminalTool")
                .map(|n| {
                    let sheet = n.string("sheet");
                    assert!(olo_rex::TerminalSheet::named(sheet).is_some());
                    assert!(n.callbacks.is_empty());
                    sheet
                })
                .collect::<Vec<_>>();
            assert_eq!(tools, sheets);
            Description::read(layout).unwrap().layout.resume
        }

        fn change(vm: &mut Runtime, step: &str) {
            let id = vm.last_view().walk().find(|n| n.kind == "TerminalLayout").unwrap().callbacks["change"];
            vm.invoke(id, &[format!("setup:{step}").into()]).unwrap();
        }

        fn press(vm: &mut Runtime, key: &str) {
            let id = vm.last_view().walk().find(|n| n.key == key).unwrap().callbacks["press"];
            vm.invoke(id, &[]).unwrap();
        }

        let package = Package::open(std::path::Path::new("../../data/otalk/apps/rex")).unwrap();
        let program = std::sync::Arc::new(package.effective(&[]).unwrap().compile(&[]).unwrap());
        let mut vm = Runtime::new(program.clone()).unwrap();
        vm.open().unwrap();
        vm.advance(0).unwrap();
        let first = render(&mut vm, "", &[]);
        assert_eq!(first, "welcome");
        change(&mut vm, &first);
        render(&mut vm, "welcome", &["palette"]);
        press(&mut vm, "advance");
        render(&mut vm, "styling", &["appearance"]);
        press(&mut vm, "advance");
        render(&mut vm, "integrations", &["agents", "permissions"]);
        press(&mut vm, "cancel-setup");
        assert_eq!(render(&mut vm, "", &[]), "integrations");

        let snapshot = vm.window_state();
        let mut restored = Runtime::new(program).unwrap();
        restored.restore_window(&snapshot).unwrap();
        let next = render(&mut restored, "", &[]);
        assert_eq!(next, "integrations");
        change(&mut restored, &next);
        render(&mut restored, "integrations", &["agents", "permissions"]);
        press(&mut restored, "advance");
        render(&mut restored, "migrate", &["migration", "migration-agent"]);
        press(&mut restored, "advance");
        render(&mut restored, "devices", &["devices"]);
        press(&mut restored, "advance");
        render(&mut restored, "finish", &["shortcuts"]);
        press(&mut restored, "review-import");
        assert_eq!(render(&mut restored, "migrate", &["migration", "migration-agent"]), "migrate");
        change(&mut restored, "welcome");
        assert_eq!(render(&mut restored, "welcome", &["palette"]), "welcome");
        change(&mut restored, "finish");
        render(&mut restored, "finish", &["shortcuts"]);
        press(&mut restored, "advance");
        assert_eq!(render(&mut restored, "", &[]), "welcome");
    }

    #[test]
    fn cursor_settings_follow_the_otalk_view_and_validate_live_edits() {
        let package = Package::open(std::path::Path::new("../../data/otalk/apps/rex")).unwrap();
        let program = package.effective(&[]).unwrap().compile(&[]).unwrap();
        let mut vm = otalk_runtime::Runtime::new(std::sync::Arc::new(program)).unwrap();
        vm.open().unwrap();
        vm.advance(0).unwrap();
        vm.setting("cursorThickness", 1.5.into()).unwrap();
        vm.setting("cursorRounded", true.into()).unwrap();
        vm.setting("cursorGlide", true.into()).unwrap();
        let tree = vm.render(1080., 700.).unwrap();
        let layout = tree.walk().find(|n| n.kind == "TerminalLayout").unwrap();
        let mut panes = one(layout, "WorkspaceArea").unwrap().clone();
        let base = Description::read(&evaluated()).unwrap().layout.panes;
        assert_eq!(area(&panes).unwrap(), base.with_cursor(Some(1.5), true, true).unwrap());
        assert_ne!(area(&panes).unwrap(), base);
        let grid = panes.children.iter_mut().find(|n| n.kind == "PaneGrid").unwrap();
        grid.props.insert("cursor_thickness".into(), 3.5.into());
        assert!(area(&panes).is_err());
    }

    #[test]
    fn a_layer_can_size_each_list_preview_or_leave_it_out() {
        let mut tree = evaluated();
        let read = |tree: &Node| Description::read(tree).unwrap().layout.navigator.unwrap();
        assert_eq!(read(&tree).preview_rows(NavigationList::ActivityList), 4);
        let navigator = tree.children.iter_mut().find(|n| n.kind == "Navigator").unwrap();
        navigator.children.reverse();
        for entry in &mut navigator.children {
            for child in &mut entry.children {
                if child.kind == "ActivityList" {
                    child.props.remove("preview_rows");
                }
            }
        }
        assert_eq!(read(&tree).preview_rows(NavigationList::ActivityList), 0);
        assert_eq!(read(&tree).preview_rows(NavigationList::HostTree), 4);
        let navigator = tree.children.iter_mut().find(|n| n.kind == "Navigator").unwrap();
        let list = navigator.children.iter_mut().flat_map(|e| &mut e.children).find(|c| c.kind == "HostTree").unwrap();
        list.props.insert("preview_rows".into(), (-1).into());
        assert!(Description::read(&tree).is_err());
    }

    #[test]
    fn the_activity_map_can_be_enabled_in_otalk_and_defaults_to_icons() {
        let package = Package::open(std::path::Path::new("../../data/otalk/apps/rex")).unwrap();
        let program = package.effective(&[]).unwrap().compile(&[]).unwrap();
        let mut vm = otalk_runtime::Runtime::new(std::sync::Arc::new(program)).unwrap();
        vm.open().unwrap();
        vm.advance(0).unwrap();
        for enabled in [false, true, false] {
            vm.setting("activityPaneMap", enabled.into()).unwrap();
            let tree = vm.render(900., 600.).unwrap();
            let rail = tree.walk().find(|n| n.kind == "Navigator").unwrap();
            assert_eq!(navigator(rail).unwrap().activity_minimap(), enabled);
        }
    }

    #[test]
    fn german_command_captions_leave_filters_aliases_and_actions_intact() {
        crate::catalog::test_language::in_language("de", || {
            let tree = evaluated();
            let source = one(&tree, "CommandBrowser").unwrap();
            let commands = browser(source).unwrap();
            assert_eq!(commands.title, "Befehle und Tastenkürzel für Olo Rex Client");
            assert_eq!(commands.palette, "Befehlspalette für Olo Rex Client");
            assert_eq!(commands.command, "Befehl");
            assert_eq!(commands.shortcut, "Tastenkürzel");
            assert_eq!(commands.source, "Quelle");
            assert!(commands.categories.iter().any(|(label, filter)| label == "Alle Befehle" && filter == "all"));
            assert!(commands.tools.iter().any(|(_, action)| action == "shortcut.copy_lua"));
            let workspace = commands.pages.iter().find(|p| p.id == "workspaces").unwrap();
            assert!(workspace.keywords.iter().any(|s| s == "switch"));
            assert!(workspace.commands.iter().any(|(_, id)| id == "session.switch"));
            let sessions = workspace.children.iter().find(|p| p.id == "cmd-sessions").unwrap();
            assert_eq!(sessions.title, "Sitzungen und Tabs");
            assert_eq!(sessions.groups, ["Session", "Tab", "Window"]);
        });
    }

    #[test]
    fn a_report_can_choose_order_and_labels_but_cannot_request_an_identity_or_callback() {
        let mut tree = evaluated();
        assert!(Description::read(&tree).unwrap().report.is_some());
        let book = tree.children.iter_mut().find(|n| n.kind == "ReportBook").unwrap();
        assert_eq!(book.children.len(), 4);
        book.children.reverse();
        assert!(report(book).is_ok());
        let field = &mut book.children[0].children[0];
        let saved = field.props.insert("source".into(), "endpoint".into()).unwrap();
        assert!(report(book).is_err());
        book.children[0].children[0].props.insert("source".into(), saved);
        book.children[0].children[0].callbacks.insert("press".into(), 1);
        assert!(report(book).is_err());
        tree.children.retain(|n| n.kind != "ReportBook");
        assert!(Description::read(&tree).unwrap().report.is_none());
    }

    #[test]
    fn only_recognized_controls_can_bind_to_the_terminal() {
        let mut tree = evaluated();
        let panes = one(&tree, "WorkspaceArea").unwrap().clone();
        tree.children.push(panes);
        assert!(Description::read(&tree).is_err());
        tree.children.pop();
        tree.children.retain(|n| n.kind != "StatusLine");
        assert!(Description::read(&tree).unwrap().layout.status.is_none());
        tree.children[0].callbacks.insert("press".into(), 1);
        assert!(Description::read(&tree).is_err());
    }
}
