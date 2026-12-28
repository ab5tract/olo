//! Bind the evaluated OTalk controls to a live workspace. A view owns
//! presentation and commands. Its provider owns identities, terminal
//! contents, connection lifetimes and every request for permission.

use super::{Node, Props};
use olo_rex::{
    CommandBrowser, MenuEntry, MenuRole, PaneControl, StatusParts, TerminalLayout, WorkspaceArea, WorkspaceKey, WorkspaceMenu,
    navigation_rail::{NavigationAction, NavigationItem, NavigationList, Navigator},
    preferences::{Book, Editor, Item, Section},
};

pub(super) struct Description {
    pub layout: TerminalLayout,
    keys: Vec<WorkspaceKey>,
    commands: CommandBrowser,
    preferences: Book,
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
        let list = match (optional(entry, "HostTree")?, optional(entry, "ActivityList")?) {
            (Some(_), None) => NavigationList::HostTree,
            (None, Some(_)) => NavigationList::ActivityList,
            _ => return Err("Give each navigation item one list.".into()),
        };
        let action = optional(entry, "NavigationAction")?.map(|a| NavigationAction::new(a.string("label"), a.string("command")).ok_or("Check the navigation action.")).transpose()?;
        items.push(NavigationItem::new(entry.string("label"), entry.string("key"), entry.string("icon"), list, action).ok_or("Check the label and action for each list.")?);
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
    WorkspaceArea::new(parts)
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

fn browser(n: &Node) -> Result<CommandBrowser, String> {
    let mut commands = CommandBrowser {
        title: text(n, "title"),
        palette: text(n, "palette"),
        hint: text(n, "hint"),
        command: text(n, "command"),
        shortcut: text(n, "shortcut"),
        source: text(n, "source"),
        arguments: text(n, "arguments"),
        empty: text(n, "empty"),
        ..Default::default()
    };
    for c in children(n, &["CommandCategory", "CommandTool"])? {
        if c.kind == "CommandCategory" {
            commands.categories.push((text(c, "label"), text(c, "filter")));
        } else {
            commands.tools.push((text(c, "label"), text(c, "action")));
        }
    }
    Ok(commands)
}

fn preferences(n: &Node) -> Result<Book, String> {
    let mut sections = vec![];
    for section in children(n, &["PreferenceSection"])? {
        let mut items = vec![];
        for item in children(section, &["PreferenceItem"])? {
            items.push(Item { id: text(item, "setting"), label: text(item, "label"), editor: Editor::try_from(item.string("editor"))? });
        }
        sections.push(Section { id: text(section, "id"), title: text(section, "title"), items });
    }
    let book = Book { title: text(n, "title"), search: text(n, "search"), sections };
    book.validate()?;
    Ok(book)
}

impl Description {
    pub(super) fn read(n: &Node) -> Result<Self, String> {
        children(n, &["Navigator", "WorkspaceArea", "StatusLine", "AppMenu", "KeyBindings", "CommandBrowser", "PreferenceBook"])?;
        let layout = TerminalLayout {
            navigator: optional(n, "Navigator")?.map(navigator).transpose()?,
            panes: area(one(n, "WorkspaceArea")?)?,
            status: optional(n, "StatusLine")?.map(status).transpose()?,
            menus: n.children.iter().filter(|c| c.kind == "AppMenu").map(menu).collect::<Result<_, _>>()?,
        };
        let keys = children(one(n, "KeyBindings")?, &["KeyBinding"])?
            .iter()
            .map(|c| WorkspaceKey { action: text(c, "action"), keys: text(c, "keys"), mode: text(c, "mode"), args: text(c, "args"), profile: text(c, "profile") })
            .collect();
        Ok(Self { layout, keys, commands: optional(n, "CommandBrowser")?.map(browser).transpose()?.unwrap_or_default(), preferences: preferences(one(n, "PreferenceBook")?)? })
    }

    pub(super) fn install(self) -> Result<TerminalLayout, String> {
        olo_rex::set_workspace_keys(self.keys)?;
        olo_rex::preferences::install(Ok(self.preferences))?;
        olo_rex::set_command_browser(self.commands);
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
        assert_eq!(description.preferences.sections.len(), 11);
        assert_eq!(description.preferences.sections.iter().map(|s| s.items.len()).sum::<usize>(), 88);
        assert_eq!(description.layout.menus.len(), 8);
        assert_eq!(description.keys.len(), 35);
        assert_eq!(description.commands.categories.len(), 9);
        assert!(description.layout.navigator.is_some() && description.layout.status.is_some());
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
