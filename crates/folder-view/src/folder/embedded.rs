//! A local folder inside another app. The native child owns the path and
//! selection. The parent chooses a view and supplies the window menu bar.

use super::*;

pub(super) struct Hosted {
    id: u64,
    navigator: bool,
    restored: bool,
    requested: Option<(ViewMode, bool)>,
}

impl Drop for Hosted {
    fn drop(&mut self) {
        ask(FolderAsk::Closed(self.id));
    }
}

/// Native window state for another window on the current folder. It must
/// stay in the trusted host, separate from application source and callbacks.
pub struct NewFolderWindow(pub String);

#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    #[serde(flatten)]
    folder: SavedFolder,
    navigator: bool,
}

fn mode(name: &str) -> Option<ViewMode> {
    Some(match name {
        "list" => ViewMode::List,
        "icons" => ViewMode::Icons,
        "mini" => ViewMode::MiniIcons,
        "columns" => ViewMode::Columns,
        _ => return None,
    })
}

pub(super) fn mode_name(view: ViewMode) -> &'static str {
    match view {
        ViewMode::List => "list",
        ViewMode::Icons => "icons",
        ViewMode::MiniIcons => "mini",
        ViewMode::Columns => "columns",
    }
}

impl FolderWin {
    pub fn embedded(cx: &mut Cx<Self>) -> Self {
        Self::open_hosted(None, cx)
    }

    /// Only accepts the host's own saved window state.
    pub fn restored(saved: &str, cx: &mut Cx<Self>) -> Self {
        let saved = serde_json::from_str::<Kept>(saved).ok().filter(|s| s.folder.root_path().is_absolute());
        Self::open_hosted(saved, cx)
    }

    fn open_hosted(saved: Option<Kept>, cx: &mut Cx<Self>) -> Self {
        // The app's ordinary folder, Info and Find windows count up from 1.
        static NEXT: AtomicU64 = AtomicU64::new(1 << 63);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = saved.as_ref().map_or_else(fs::home, |s| s.folder.root_path());
        let view = saved.as_ref().map_or(ViewMode::List, |s| s.folder.view);
        let navigator = saved.as_ref().is_none_or(|s| s.navigator);
        crate::holder().register(id, cx.messenger());
        let mut window = Self::new(id, path, view, crate::hidden(), cx);
        window.hosted = Some(Hosted { id, navigator, restored: saved.is_some(), requested: None });
        if let Some(Kept { folder: saved, .. }) = saved {
            if saved.own_sort {
                window.sort = Some(saved.sort);
            }
            window.restore_columns(saved.location_path().as_deref(), &saved.selected_paths());
        }
        window
    }

    /// An unrelated redraw can arrive before the view change reaches
    /// the caller. Only a changed request should override the native choice.
    pub fn configure(&mut self, view: &str, navigator: bool, cx: &mut Cx<Self>) {
        let Some(style) = mode(view) else { return };
        let Some(hosted) = &mut self.hosted else { return };
        let previous = hosted.requested.replace((style, navigator));
        // A new window starts with its own copy of the source defaults.
        // Its opening folder and display come from the native window.
        if previous.is_none() && hosted.restored {
            if self.view != style {
                cx.emit(mode_name(self.view).to_owned());
            }
            if hosted.navigator != navigator {
                cx.emit(navigator_event(hosted.navigator));
            }
            return;
        }
        let change_mode = self.view != style && previous.is_none_or(|p| p.0 != style);
        if hosted.navigator != navigator && previous.is_none_or(|p| p.1 != navigator) {
            hosted.navigator = navigator;
            cx.invalidate();
        }
        if change_mode {
            self.set_view(style);
            cx.invalidate();
        }
    }

    pub(super) fn navigator_visible(&self) -> bool {
        self.hosted.as_ref().map_or_else(crate::show_navigator, |h| h.navigator)
    }

    pub(super) fn toggle_navigator(&mut self, cx: &mut Cx<Self>) {
        let Some(hosted) = &mut self.hosted else { return };
        hosted.navigator = !hosted.navigator;
        cx.emit(navigator_event(hosted.navigator));
    }

    pub fn otalk_menus(&self, cx: &WindowCx) -> Vec<Menu> {
        self.menus(cx, crate::can_paste(), &crate::places(), &crate::undo_names())
    }

    pub fn otalk_command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        if self.hosted.is_none() || olo_kit::agent::invoking() || matches!(command, "close" | "quit") {
            return false;
        }
        // The native menus decide which commands and places are currently
        // available. Do not pass arbitrary paths or command names to run().
        if !self.otalk_menus(cx).iter().any(|menu| menu.entries("").entries.iter().any(|item| item.enabled && item.command == command)) {
            return false;
        }
        self.run(command, cx);
        true
    }

    pub(super) fn new_window(&self, dir: PathBuf, cx: &mut Cx<Self>) {
        let (path, path_bytes) = encode_saved_path(&dir);
        let state = SavedFolder {
            path,
            path_bytes,
            location: None,
            location_bytes: None,
            view: self.view,
            sort: self.sort.unwrap_or((SortKey::Name, true)),
            own_sort: self.sort.is_some(),
            size: self.size,
            selected: Vec::new(),
            selected_bytes: Vec::new(),
        };
        if let Ok(saved) = serde_json::to_string(&Kept { folder: state, navigator: self.navigator_visible() }) {
            cx.emit(NewFolderWindow(saved));
        }
    }

    pub fn opaque_state(&self) -> Option<String> {
        self.hosted.as_ref()?;
        serde_json::to_string(&Kept { folder: self.state_for_restore(), navigator: self.navigator_visible() }).ok()
    }
}

fn navigator_event(shown: bool) -> String {
    if shown { "navigator-on" } else { "navigator-off" }.to_owned()
}
