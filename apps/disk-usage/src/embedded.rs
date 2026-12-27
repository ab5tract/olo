//! The host owns the window and toolbar. The picker, scan, file names,
//! selection and Collector stay together in one child view.

use olo_kit::{Bounds, Cx, FontWeight, Menu, Painter, Pixels, Size, WindowHandle, agent, file_panel::PanelView, files::format_size, metrics, point, px, style, theme, widgets};
use olo_theme::{Palette, Rgba, readable};
use serde_json::Value;
use std::sync::{Arc, atomic::Ordering};

use super::{
    ROOT, Saved, UsagePane, chart,
    scan::{NodeId, Tree},
};

fn capacity_colors(total: u64, free: u64, read_only: bool, p: &Palette) -> (Rgba, Option<Rgba>) {
    let used = 100 * u128::from(total.saturating_sub(free));
    if read_only || total == 0 || used < 85 * u128::from(total) {
        return (style::neutral_bar_rgba(p), None);
    }
    let (fill, ink) = if used >= 95 * u128::from(total) { (p.failure, p.failure) } else { (widgets::WARNING_AMBER, p.warning) };
    (fill, Some(readable(ink, p.panel_background, 4.5)))
}

pub(super) fn meter(g: &mut Painter, row: Bounds<Pixels>, name: &str, (total, free, read_only): (u64, u64, bool)) {
    let p = theme::palette();
    let (fill, warning) = capacity_colors(total, free, read_only, &p);
    let mut report = olo_kit::tr!("{} free of {}", format_size(free), format_size(total));
    let compact = if warning.is_some() {
        let percent = 100 * u128::from(free) / u128::from(total);
        let amount = if percent == 0 && free > 0 { "<1%".into() } else { format!("{percent}%") };
        let word = olo_kit::tr!("Warning");
        report = format!("{word} · {report} ({amount})");
        format!("{word} · {}", olo_kit::tr!("{} free", amount))
    } else {
        olo_kit::tr!("{} free", format_size(free))
    };
    let font = style::ui_font(FontWeight::NORMAL);
    let room = (row.size.width - px(metrics::CONTROL_HEIGHT + metrics::TIGHT)).max(px(0.));
    let label = if style::text_width(report.clone(), style::PLAIN_SIZE, font.clone()) <= room { report.clone() } else { compact };
    let ink = warning.map_or_else(|| style::secondary_text(&p), style::c);
    let text = style::label_fit(g, row.right(), row.center().y, style::Align::Right, label, style::PLAIN_SIZE, font, ink, room);
    let bar = Bounds::from_corners(row.origin, point(text.left() - px(metrics::TIGHT), row.bottom()));
    if bar.size.width >= px(metrics::CONTROL_HEIGHT) {
        let used = total.saturating_sub(free) as f32 / total.max(1) as f32;
        widgets::level_bar(g, bar, used, Some(style::c(fill)), &p);
    }
    g.agent(agent::Node { role: "ProgressBar", name: Some(name.to_owned().into()), value: Some(report.into()), bounds: row, enabled: true, ..Default::default() });
}

pub(super) struct Host {
    pub(super) panel: Option<WindowHandle<PanelView>>,
    pub(super) collector: bool,
    room: Option<Size<Pixels>>,
    last: &'static str,
    map: Option<MapLayout>,
}

struct MapLayout {
    source: (u64, NodeId, u64, usize),
    palette: Arc<Palette>,
    depth: usize,
}

impl Default for Host {
    fn default() -> Self {
        Self { panel: None, collector: true, room: None, last: "", map: None }
    }
}

impl UsagePane {
    // A hover or a selection changes the paint but not the slices.
    pub(super) fn refresh_chart(&mut self, tree: &Tree, palette: &Arc<Palette>, rings: usize) {
        let source = (self.epoch, self.folder, tree.generation, rings);
        if let Some(map) = self.host.as_ref().and_then(|host| host.map.as_ref())
            && map.source == source
            && Arc::ptr_eq(&map.palette, palette)
        {
            return;
        }
        self.slices = Arc::new(chart::layout(tree, self.folder, palette, rings, self.host.is_some()));
        if let Some(host) = &mut self.host {
            let depth = self.slices.iter().map(|s| s.ring).max().unwrap_or(1);
            host.map = Some(MapLayout { source, palette: palette.clone(), depth });
        }
    }

    pub(super) fn visible_rings(&self) -> Option<usize> {
        self.host.as_ref()?.map.as_ref().map(|layout| layout.depth)
    }

    /// Make one child for the picker and map. Keep it when the toolbar changes.
    pub fn embedded(cx: &mut Cx<Self>) -> Self {
        let mut view = Self::new(None, cx);
        view.host = Some(Host::default());
        view
    }

    /// Hiding the Collector leaves its contents intact.
    pub fn configure(&mut self, collector: bool, cx: &mut Cx<Self>) {
        if let Some(host) = &mut self.host
            && host.collector != collector
        {
            host.collector = collector;
            cx.invalidate();
        }
    }

    pub(super) fn room(&self, cx: &Cx<Self>) -> (f32, f32) {
        if let Some(host) = &self.host {
            let room = host.room.unwrap_or_default();
            return (room.width.into(), room.height.into());
        }
        let size = cx.viewport_size();
        (f32::from(size.width) - 2.0 * metrics::WINDOW_INSET, size.height.into())
    }

    pub(super) fn resized(&mut self, bounds: &Bounds<Pixels>, cx: &mut Cx<Self>) {
        if let Some(host) = &mut self.host
            && host.room != Some(bounds.size)
        {
            host.room = Some(bounds.size);
            cx.invalidate();
        }
    }

    fn state(&self) -> &'static str {
        let Some(scan) = &self.scan else { return "volumes" };
        if self.busy.is_some() {
            return "busy";
        }
        match (scan.running(), self.folder == ROOT) {
            (true, true) => "scanning",
            (true, false) => "scanning-inside",
            (false, true) => "ready",
            (false, false) => "ready-inside",
        }
    }

    // Counts and paths change throughout a scan. Only changes to the
    // controls available in the toolbar need a round trip to the host.
    pub(super) fn tell_host(&mut self, cx: &mut Cx<Self>) {
        let state = self.state();
        if let Some(host) = &mut self.host
            && host.last != state
        {
            host.last = state;
            cx.emit(state.to_owned());
        }
    }

    /// The native window may offer these menus beside its own.
    pub fn otalk_menus(&self) -> Vec<Menu> {
        if self.host.is_some() { self.menus() } else { Vec::new() }
    }

    fn accepts_menu_command(&self, command: &str, invoked: bool) -> bool {
        !invoked && !matches!(command, "close" | "quit") && self.otalk_menus().iter().any(|m| m.find_action(command).is_some_and(|a| a.enabled))
    }

    /// For commands from the host's native menus only. Recheck the menu
    /// because the selection or volumes may have changed since it opened.
    pub fn otalk_command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        if !self.accepts_menu_command(command, olo_kit::agent::invoking()) {
            return false;
        }
        // A dismissed popup may have been over a different item.
        self.context = None;
        self.do_command(command, cx);
        true
    }

    /// The app may ask to navigate, stop, rescan or show a native picker.
    /// Paths and file operations are never accepted here.
    pub fn otalk_action(&mut self, command: &str, cx: &mut Cx<Self>) {
        if let Some(action) = self.navigation(command) {
            self.do_command(action, cx);
        }
    }

    fn navigation(&self, command: &str) -> Option<&'static str> {
        let host = self.host.as_ref()?;
        if self.busy.is_some() {
            return (command == "stop").then_some("stop-removing");
        }
        if host.panel.is_some() {
            return None;
        }
        match command {
            "scan-folder" => Some("scan-folder"),
            "volumes" if self.scan.is_some() => Some("volumes"),
            "up" if self.scan.is_some() && self.folder != ROOT => Some("up"),
            "rescan" if self.scan.as_ref().is_some_and(|s| !s.running()) => Some("rescan"),
            "stop" if self.scan.as_ref().is_some_and(|s| s.running()) => Some("stop"),
            _ => None,
        }
    }

    pub(super) fn saved(&self) -> Saved {
        let Some(scan) = &self.scan else { return Saved::default() };
        let tree = scan.tree.read().unwrap();
        if let Some(saved) = &self.restore {
            return Saved { root: Some(tree.root.clone()), folder: saved.folder.clone(), collected: saved.collected.clone() };
        }
        Saved { root: Some(tree.root.clone()), folder: Some(tree.path(self.folder)), collected: self.collected.iter().map(|&c| tree.path(c)).collect() }
    }

    /// Keep this in the host's private reload state. It contains local paths.
    pub fn otalk_save(&self) -> Value {
        serde_json::to_value(self.saved()).unwrap_or_default()
    }

    /// Restore only state the trusted host saved for this window. A script
    /// must never supply the value. Selection waits until the scan finishes.
    pub fn otalk_restore(&mut self, saved: &Value, cx: &mut Cx<Self>) {
        if self.host.is_none() || self.busy.is_some() {
            return;
        }
        let Ok(saved) = serde_json::from_value::<Saved>(saved.clone()) else { return };
        match saved.root.as_ref() {
            Some(root) if root.is_absolute() => {
                self.start_scan(root.clone(), cx);
                self.restore = Some(saved);
            }
            None if self.scan.is_some() => self.show_volumes(cx),
            _ => {}
        }
    }
}

impl Drop for UsagePane {
    fn drop(&mut self) {
        if let Some(host) = &mut self.host {
            if let Some(panel) = host.panel.take() {
                panel.close();
            }
            if let Some(scan) = &self.scan {
                scan.cancel();
            }
            if let Some((_, stop)) = &self.busy {
                stop.store(true, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::Path,
        sync::{Arc, atomic::AtomicBool},
    };

    use olo_sync::RwLock;

    use super::*;
    use crate::scan::{Node, Progress, Scan, Tree};

    #[test]
    fn only_writable_volumes_warn_and_their_words_stay_readable() {
        for p in [Palette::light(), Palette::dark()] {
            let normal = (style::neutral_bar_rgba(&p), None);
            for (total, free) in [(100, 16), (0, 0), (100, 101), (u64::MAX, u64::MAX / 2)] {
                assert_eq!(capacity_colors(total, free, false, &p), normal);
            }
            for (free, color) in [(15, widgets::WARNING_AMBER), (6, widgets::WARNING_AMBER), (5, p.failure), (0, p.failure)] {
                let (bar, text) = capacity_colors(100, free, false, &p);
                assert_eq!(bar, color);
                assert!(olo_theme::contrast(text.unwrap(), p.panel_background) >= 4.5);
                assert_eq!(capacity_colors(100, free, true, &p), normal);
            }
        }
    }

    fn pane() -> UsagePane {
        let mut view = UsagePane::empty();
        view.host = Some(Host::default());
        view
    }

    #[test]
    fn the_host_reuses_slices_while_the_selection_changes() {
        let mut view = pane();
        let mut tree = Tree::new(Path::new("/sample"));
        let look = Arc::new(Palette::light());
        view.refresh_chart(&tree, &look, chart::RINGS);
        let first = view.slices.clone();
        view.selected = Some(ROOT);
        view.refresh_chart(&tree, &look, chart::RINGS);
        assert!(Arc::ptr_eq(&first, &view.slices));
        tree.generation += 1;
        view.refresh_chart(&tree, &look, chart::RINGS);
        assert!(!Arc::ptr_eq(&first, &view.slices));
    }

    fn measured() -> UsagePane {
        let mut view = pane();
        let mut tree = Tree::new(Path::new("/sample"));
        for (name, parent, folder) in [("Island", ROOT, true), ("Ferry", 1, false)] {
            let id = tree.nodes.len() as u32;
            tree.nodes[parent as usize].children.push(id);
            tree.nodes.push(Node { name: name.into(), size: 4096, parent, dir: folder, files: 1, children: Vec::new(), unreadable: false, gone: false });
        }
        view.scan = Some(Scan { tree: Arc::new(RwLock::new(tree)), progress: Arc::new(Progress::default()) });
        view
    }

    #[test]
    fn scripts_can_navigate_but_cannot_call_native_item_commands() {
        let mut view = measured();
        view.selected = Some(1);
        view.collect(1);
        let menus = view.otalk_menus();
        for restricted in ["scan-home", "collect", "collector-trash", "collector-delete", "trash", "delete", "open-item", "copy-path"] {
            assert!(menus.iter().any(|m| m.find_action(restricted).is_some_and(|item| item.enabled)), "{restricted}");
            assert_eq!(view.navigation(restricted), None);
            assert!(view.accepts_menu_command(restricted, false));
            assert!(!view.accepts_menu_command(restricted, true));
        }
        for host_command in ["quit", "close"] {
            assert!(menus[0].find_action(host_command).is_some());
            assert_eq!(view.navigation(host_command), None);
            assert!(!view.accepts_menu_command(host_command, false));
        }
        for unknown in ["scan:/sample", "uncollect:1"] {
            assert!(menus.iter().all(|m| m.find_action(unknown).is_none()));
            assert_eq!(view.navigation(unknown), None);
        }
        assert_eq!(view.navigation("undo"), None);
        assert_eq!(view.navigation("redo"), None);
    }

    #[test]
    fn the_toolbar_tracks_progress_navigation_and_cancellation() {
        let picker = pane();
        assert_eq!(picker.state(), "volumes");
        assert_eq!(picker.navigation("scan-folder"), Some("scan-folder"));
        assert_eq!(picker.navigation("rescan"), None);
        let mut view = measured();
        let progress = view.scan.as_ref().unwrap().progress.clone();
        assert_eq!(view.state(), "scanning");
        assert_eq!(view.navigation("up"), None);
        assert_eq!(view.navigation("stop"), Some("stop"));
        view.folder = 1;
        assert_eq!(view.state(), "scanning-inside");
        assert_eq!(view.navigation("up"), Some("up"));
        progress.done.store(true, Ordering::Relaxed);
        assert_eq!(view.state(), "ready-inside");
        view.folder = ROOT;
        assert_eq!(view.state(), "ready");
        assert_eq!(view.navigation("rescan"), Some("rescan"));
        let stop = Arc::new(AtomicBool::new(false));
        view.busy = Some(("Moving".to_owned(), stop.clone()));
        assert_eq!(view.state(), "busy");
        assert_eq!(view.navigation("volumes"), None);
        assert_eq!(view.navigation("rescan"), None);
        assert_eq!(view.navigation("stop"), Some("stop-removing"));
        drop(view);
        assert!(stop.load(Ordering::Relaxed));
        assert!(progress.cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn a_file_cannot_replace_the_folder_being_restored() {
        fn read(root: &Path) -> Scan {
            let (tick, next) = std::sync::mpsc::channel();
            let scan = crate::scan::start(root.to_owned(), move || {
                let _ = tick.send(());
            });
            while scan.running() {
                next.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            }
            scan
        }

        let scratch = crate::test_dir::new("disk-usage-restore-");
        let root = scratch.path();
        let reports = root.join("Reports");
        let notes = root.join("Notes");
        std::fs::create_dir(&reports).unwrap();
        std::fs::write(&notes, "Draft").unwrap();
        let mut original = pane();
        let scan = read(root);
        original.folder = scan.tree.read().unwrap().find(&reports).unwrap();
        let note = scan.tree.read().unwrap().find(&notes).unwrap();
        original.scan = Some(scan);
        original.collect(note);
        let saved = original.otalk_save();

        std::fs::rename(&reports, root.join("Archive")).unwrap();
        std::fs::write(&reports, "Summary").unwrap();
        let mut restored = pane();
        restored.scan = Some(read(root));
        restored.restore = Some(serde_json::from_value(saved).unwrap());
        restored.restore();
        assert_eq!(restored.folder, ROOT);
        assert_eq!(restored.state(), "ready");
        let tree = restored.scan.as_ref().unwrap().tree.read().unwrap();
        assert!(tree.children(restored.folder, 0).contains(&tree.find(&reports).unwrap()));
        assert_eq!(restored.collected, vec![tree.find(&notes).unwrap()]);
    }

    #[test]
    fn a_host_reload_restores_one_collected_ancestor_after_the_scan() {
        let mut view = measured();
        view.folder = 1;
        view.collect(2);
        view.collect(1);
        assert_eq!(view.collected_size(), 4096);
        let saved = view.otalk_save();
        assert_eq!(saved["folder"], "/sample/Island");
        assert_eq!(saved["collected"], serde_json::json!(["/sample/Island"]));
        let mut restored = measured();
        restored.restore = Some(serde_json::from_value(saved.clone()).unwrap());
        restored.restore();
        assert!(restored.collected.is_empty());
        assert_eq!(restored.otalk_save(), saved);
        restored.scan.as_ref().unwrap().progress.done.store(true, Ordering::Relaxed);
        restored.restore();
        assert_eq!(restored.folder, 1);
        assert_eq!(restored.collected, vec![1]);
        let confirmation = restored.epoch;
        restored.reset_scan();
        assert_ne!(restored.epoch, confirmation);
        assert!(restored.collected.is_empty());
        assert_eq!(restored.folder, ROOT);
    }
}
