//! Keep native resources with the approved host and outside the VM.
//! A live layer can arrange a component and receive its documented events.
//! Menu commands, file paths, process handles and pictures stay here.

pub(crate) use themes::Target as ThemeTarget;
mod themes;

use super::*;
use crate::{Foundation, HubEvent};
use olo_kit::{Child, DropAccept, DropOffer, Dropped, Menu, Pixels, Point, View as _, WindowCx};
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Platform {
    session: Option<Session>,
    binding: Option<Arc<()>>,
    pending: Option<String>,
    pub(crate) workspace: Option<olo_rex::NewWorkspace>,
    action: String,
    capture_on_open: bool,
    pane_scroll: Option<(String, ScrollHandle)>,
    layout_error: Option<String>,
}

enum Session {
    Terminal(olo_rex::TerminalSurface),
    Files(Child<olo_tracker::FolderPane>),
    Activity(Child<olo_activity::Activity>),
    Disk(Child<olo_disk_usage::UsagePane>),
    Capture(olo_screenshot::CaptureParts),
}

pub(super) fn component(n: &Node) -> bool {
    matches!(n.kind.as_str(), "FolderView" | "ActivityBrowser" | "TerminalLayout" | "VolumePicker" | "UsageMap" | "CapturePreview" | "CaptureDestination" | "CaptureActions")
}

// A native child belongs to a single visible slot. An enclosing script
// control must never intercept clicks meant for a file or process view.
fn safe(n: &Node, blocked: bool, seen: &mut HashSet<String>) -> bool {
    let blocked = blocked || n.flag("away") || n.flag("disabled");
    if component(n) {
        return !blocked && n.callbacks.keys().all(|name| name == "change") && seen.insert(n.kind.clone());
    }
    let blocked = blocked || !n.callbacks.is_empty() || !matches!(n.kind.as_str(), "Panel" | "Split" | "Pane" | "Section" | "ItemList" | "Form" | "Labeled" | "FieldRow" | "Column" | "Row");
    n.children.iter().all(|c| safe(c, blocked, seen))
}

pub(crate) fn slot(view: &View, host: Foundation) -> Option<&Node> {
    if matches!(host, Foundation::None | Foundation::Calculator) {
        return None;
    }
    let mut seen = HashSet::new();
    if !view.nodes.iter().all(|n| safe(n, false, &mut seen)) {
        return None;
    }
    let mut nodes = view.walk().filter(|n| {
        !n.flag("away")
            && match host {
                Foundation::Files => n.kind == "FolderView",
                Foundation::Activity => n.kind == "ActivityBrowser",
                Foundation::Rex => n.kind == "TerminalLayout",
                Foundation::Storage => matches!(n.kind.as_str(), "VolumePicker" | "UsageMap"),
                Foundation::Capture => n.kind == "CapturePreview",
                _ => false,
            }
    });
    let first = nodes.next()?;
    nodes.next().is_none().then_some(first)
}

impl Platform {
    pub(crate) fn opening(&mut self, host: Foundation, window: u64, snapshot: bool, restarted: bool) {
        // The hub gives window 1 to the initial launch if it has no snapshot.
        // A restart can lose that snapshot. Later launches in the same
        // process still count as explicit requests to open Screenshot.
        let resumed = snapshot || (window == 1 && restarted);
        self.capture_on_open = host == Foundation::Capture && !resumed;
    }

    fn take_capture_request(&mut self) -> bool {
        std::mem::take(&mut self.capture_on_open)
    }

    // These panes set the title on navigation. Folder names stay in
    // native code, outside the app’s state and callbacks.
    pub(crate) fn owns_title(&self) -> bool {
        matches!(self.session, Some(Session::Files(_) | Session::Disk(_)))
    }

    pub(crate) fn new_folder(&mut self, state: String) {
        self.pending = Some(state);
    }

    fn forward(w: &mut Window, binding: &Arc<()>, event: &str, cx: &mut Cx<Window>) {
        if !w.controls.platform.binding.as_ref().is_some_and(|id| Arc::ptr_eq(id, binding)) {
            return;
        }
        w.native_event(event, Arc::downgrade(binding), cx);
    }

    pub(crate) fn sync(&mut self, host: Foundation, view: &View, saved: Option<&Value>, cx: &mut Cx<Window>) {
        // Reattaching a preview after a live edit must not ask again.
        let request_capture = self.take_capture_request();
        self.layout_error = None;
        let Some(n) = slot(view, host) else {
            self.binding = None;
            self.session = None;
            self.action.clear();
            return;
        };
        // Validate the full description before changing the running surface.
        // A rejected edit must not replace a shell or trigger a command.
        let mut layout = None;
        if host == Foundation::Rex {
            match workspace::Description::read(n).and_then(workspace::Description::install) {
                Ok(value) => layout = Some(value),
                Err(problem) => {
                    self.layout_error = Some(problem);
                    return;
                }
            }
        }
        if self.session.is_none() {
            let id = Arc::new(());
            self.binding = Some(id.clone());
            self.session = Some(match host {
                Foundation::Rex => {
                    let workspace = olo_rex::TerminalSurface::new(cx, saved.and_then(|s| s.get("workspace")?.as_str()), self.workspace.take());
                    workspace.subscribe(cx, move |w, e, cx| Self::forward(w, &id, e, cx));
                    Session::Terminal(workspace)
                }
                Foundation::Files => {
                    let prior = self.pending.take().or_else(|| saved?.get("folder")?.as_str().map(str::to_owned));
                    let pane = cx.new_view(move |cx| match prior {
                        Some(state) => olo_tracker::FolderPane::restored(&state, cx),
                        None => olo_tracker::FolderPane::embedded(cx),
                    });
                    let owner = id.clone();
                    cx.subscribe(&pane, move |w, e: &olo_tracker::NewFolderWindow, _| {
                        if w.controls.platform.binding.as_ref().is_some_and(|id| Arc::ptr_eq(id, &owner)) {
                            w.native_folder(HubEvent::OpenFolder(e.0.clone()));
                        }
                    });
                    cx.subscribe(&pane, move |w, e: &String, cx| Self::forward(w, &id, e, cx));
                    Session::Files(pane)
                }
                Foundation::Storage => {
                    let pane = cx.new_view(olo_disk_usage::UsagePane::embedded);
                    cx.subscribe(&pane, move |w, e: &String, cx| Self::forward(w, &id, e, cx));
                    if let Some(state) = saved.and_then(|s| s.get("disk")) {
                        pane.update(cx, |p, cx| p.otalk_restore(state, cx));
                    }
                    Session::Disk(pane)
                }
                Foundation::Activity => {
                    let sample = std::env::var_os("OLO_TEST_DESKTOP").is_some();
                    let pane = cx.new_view(move |cx| if sample { olo_activity::Activity::example(cx) } else { olo_activity::Activity::embedded(cx) });
                    cx.subscribe(&pane, move |w, e: &String, cx| Self::forward(w, &id, e, cx));
                    Session::Activity(pane)
                }
                Foundation::Capture => {
                    let parts = if request_capture { olo_screenshot::CaptureParts::new(cx) } else { olo_screenshot::CaptureParts::restored(cx) };
                    cx.subscribe(&parts.session, move |w, e: &olo_screenshot::CaptureChanged, cx| Self::forward(w, &id, &e.0, cx));
                    Session::Capture(parts)
                }
                _ => unreachable!(),
            });
        }
        match self.session.as_ref().unwrap() {
            Session::Terminal(c) => {
                let page = n.string("setup");
                let slot = n.children.iter().find(|c| c.kind == "PaneContent").map_or("", |c| c.string("slot"));
                if slot.is_empty() {
                    self.pane_scroll = None;
                } else if self.pane_scroll.as_ref().is_none_or(|(shown, _)| shown != page) {
                    self.pane_scroll = Some((page.to_owned(), ScrollHandle::new()));
                }
                c.configure(n.string("navigation"), page, layout.expect("checked terminal layout"), cx);
                // Changing the pane invalidates its native view. Do it when
                // the VM presents a new view, never during a repaint.
                c.pane_content(slot, Self::content, cx);
            }
            Session::Files(c) => c.update(cx, |p, cx| p.configure(n.string("mode"), n.flag("navigator"), cx)),
            Session::Activity(c) => {
                let sections = n.props.get("sections").and_then(Value::as_array).into_iter().flatten().take(32).filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
                c.update(cx, |p, cx| p.configure(n.string("section"), &sections, cx));
            }
            Session::Disk(c) => {
                c.update(cx, |p, cx| p.configure(n.flag("collector"), cx));
                let action = n.string("action");
                if self.action != action {
                    self.action = action.to_owned();
                    if matches!(action, "scan-folder" | "rescan" | "up" | "volumes" | "stop") {
                        c.update(cx, |p, cx| p.otalk_action(action, cx));
                        let id = self.binding.clone().unwrap();
                        let parent = cx.view_ref();
                        cx.on_next_frame(move |cx| parent.update(cx, move |w, cx| Self::forward(w, &id, "handled", cx)));
                    }
                }
            }
            Session::Capture(parts) => {
                let name = view.walk().find(|c| c.kind == "CaptureDestination").map_or("", |c| c.string("name"));
                parts.set_folder_name(name, cx);
                parts.session.update(cx, |p, cx| {
                    p.set_preview_name(n.string("name"), cx);
                    p.configure(
                        n.flag("window"),
                        n.flag("border"),
                        n.flag("pointer"),
                        n.props.get("delay").and_then(Value::as_i64).unwrap_or(0),
                        n.string("filename"),
                        n.props.get("format").and_then(Value::as_i64).unwrap_or(0),
                        cx,
                    )
                })
            }
        }
    }

    pub(crate) fn state(&self, cx: &WindowCx) -> Value {
        match self.session.as_ref() {
            Some(Session::Terminal(c)) => serde_json::json!({"workspace":c.snapshot(cx)}),
            Some(Session::Files(pane)) => serde_json::json!({"folder":pane.read(cx).opaque_state()}),
            Some(Session::Disk(pane)) => serde_json::json!({"disk":pane.read(cx).otalk_save()}),
            _ => Value::Null,
        }
    }

    // The layer can offer one of these sheets. It cannot supply a
    // command, a host or an invitation, or press the button itself.
    pub(super) fn terminal_tool(&self, n: &Node, cx: &Cx<Window>) -> Element {
        let Some(sheet) = olo_rex::TerminalSheet::named(n.string("sheet")) else {
            return Button::new("Unavailable").enabled(false).into_element();
        };
        let body = n.string("data");
        if !body.is_empty() && (sheet != olo_rex::TerminalSheet::QuickApply || body.len() > 1024) {
            return Button::new("Unavailable").enabled(false).into_element();
        }
        let binding = self.binding.clone();
        let key = n.key.clone();
        let origin = (n.start, n.end);
        let data = body.to_owned();
        Button::new(sheet.title())
            .enabled(!n.flag("disabled") && n.callbacks.is_empty() && matches!(self.session, Some(Session::Terminal(_))))
            .on_click(cx.listener(move |w, _, cx| {
                let platform = &w.controls.platform;
                if let (Some(old), Some(live), Some(Session::Terminal(pane))) = (&binding, &platform.binding, &platform.session)
                    && Arc::ptr_eq(old, live)
                    && platform.layout_error.is_none()
                    && let Some(node) = w.component_node(&key)
                    && node.kind == "TerminalTool"
                    && !node.flag("hidden")
                    && !node.flag("disabled")
                    && node.callbacks.is_empty()
                    && (node.start, node.end) == origin
                    && olo_rex::TerminalSheet::named(node.string("sheet")) == Some(sheet)
                    && node.string("data") == data
                {
                    pane.open_tool(sheet, &data, cx);
                }
            }))
            .into_element()
    }

    // The pane view lays itself out after the window. Draw the current
    // panel with the window’s own listeners, using the split’s bounds.
    fn content(slot: &str, (width, height): (f32, f32), cx: &mut WindowCx) -> Option<Element> {
        cx.update_main_view(|w: &mut Window, cx| {
            let platform = &w.controls.platform;
            if platform.layout_error.is_some() {
                return None;
            }
            let (_, scroll) = platform.pane_scroll.as_ref()?;
            let view = w.component_view()?;
            let layout = view.walk().find(|n| n.kind == "TerminalLayout")?;
            let pane = layout.children.iter().find(|n| n.kind == "PaneContent" && n.string("slot") == slot)?;
            let panel = pane.children.first()?;
            let scroller = ScrollView::new(scroll).border(false).auto_hide(true).background(theme::palette().panel_background);
            let width = (width - scroller.vertical_bar_space()).max(1.).min(panel.number("max_width").unwrap_or(f32::MAX));
            let flow = Flow::root((width, height), false);
            let page = w.controls.element(panel, false, false, &w.gestures, flow, cx);
            let column = div().w_full().min_h(px(height)).flex().flex_col().items_center().justify_center().child(page.w_full());
            Some(scroller.child(column).into_element())
        })
        .flatten()
    }

    pub(super) fn element(&self, n: &Node) -> Element {
        if let Some(reason) = &self.layout_error {
            return olo_kit::widgets::inline_error(reason.to_owned());
        }
        let body = match (&self.session, n.kind.as_str()) {
            (Some(Session::Terminal(p)), "TerminalLayout") => p.element(),
            (Some(Session::Files(p)), "FolderView") => p.element(),
            (Some(Session::Activity(p)), "ActivityBrowser") => p.element(),
            (Some(Session::Disk(p)), "VolumePicker" | "UsageMap") => p.element(),
            (Some(Session::Capture(p)), "CapturePreview") => p.preview(),
            (Some(Session::Capture(p)), "CaptureDestination") => return p.folder(),
            (Some(Session::Capture(p)), "CaptureActions") => return p.actions(),
            _ => return div().flex().items_center().justify_center().child(StringView::new("Open this component in its installed desktop app.").lines(3)),
        };
        div().flex().flex_col().flex_1().min_h_0().min_w_0().overflow_hidden().child(body)
    }

    pub(crate) fn menus(&self, cx: &mut WindowCx) -> Vec<Menu> {
        match &self.session {
            Some(Session::Terminal(p)) => p.menus(cx),
            Some(Session::Files(p)) => p.read(cx).otalk_menus(cx),
            Some(Session::Activity(p)) => p.read(cx).otalk_menus(),
            Some(Session::Disk(p)) => p.read(cx).otalk_menus(),
            Some(Session::Capture(p)) => p.session.read(cx).otalk_menus(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn accepts_key(&self, key: &olo_kit::Keystroke) -> bool {
        match self.session {
            Some(Session::Files(_) | Session::Capture(_) | Session::Terminal(_)) => false,
            Some(Session::Activity(_)) => key.modifiers.alt && matches!(key.key.as_str(), "left" | "right"),
            Some(Session::Disk(_)) => matches!(key.key.as_str(), "escape" | "backspace") || key.modifiers.control && key.key == "up",
            _ => true,
        }
    }

    pub(crate) fn command(&self, cmd: &str, cx: &mut WindowCx) -> bool {
        match &self.session {
            Some(Session::Terminal(p)) => p.command(cmd, cx),
            Some(Session::Files(p)) => p.update(cx, |p, cx| p.otalk_command(cmd, cx)),
            Some(Session::Activity(p)) => p.update(cx, |p, cx| p.otalk_command(cmd, cx)),
            Some(Session::Disk(p)) => p.update(cx, |p, cx| p.otalk_command(cmd, cx)),
            Some(Session::Capture(p)) => p.session.update(cx, |p, cx| p.otalk_command(cmd, cx)),
            None => false,
        }
    }

    pub(crate) fn active(&self, active: bool, cx: &mut WindowCx) {
        if let Some(Session::Terminal(p)) = &self.session {
            p.active(active, cx);
        }
        if let Some(Session::Files(p)) = &self.session {
            p.update(cx, |p, cx| p.window_activated(active, cx))
        }
    }
    pub(crate) fn close(&self, cx: &mut WindowCx) {
        if let Some(Session::Terminal(p)) = &self.session {
            p.close(cx);
        }
        if let Some(Session::Files(p)) = &self.session {
            p.update(cx, |p, cx| p.window_closing(cx))
        }
    }
    pub(crate) fn pending_form(&self, pending: bool, cx: &mut WindowCx) {
        if let Some(Session::Capture(p)) = &self.session {
            p.session.update(cx, |s, cx| s.pending_form(pending, cx));
        }
    }

    pub(crate) fn prepare_upgrade(&self, cx: &mut WindowCx) {
        if let Some(Session::Terminal(p)) = &self.session {
            p.prepare_upgrade(cx);
        }
    }

    pub(crate) fn takes_drops(&self) -> bool {
        matches!(self.session, Some(Session::Files(_) | Session::Terminal(_)))
    }

    pub(crate) fn drop_over(&self, offer: Option<&DropOffer>, at: Point<Pixels>, cx: &mut WindowCx) -> Option<DropAccept> {
        match &self.session {
            Some(Session::Files(p)) => p.update(cx, |p, cx| p.drop_over(offer, at, cx)),
            Some(Session::Terminal(p)) => p.drop_over(offer, at, cx),
            _ => None,
        }
    }
    pub(crate) fn dropped(&self, files: Dropped, cx: &mut WindowCx) {
        if let Some(Session::Terminal(p)) = &self.session {
            return p.dropped(files, cx);
        }
        if let Some(Session::Files(p)) = &self.session {
            p.update(cx, |p, cx| {
                if p.takes_drops() {
                    p.dropped(files, cx);
                }
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(kind: &str, children: Vec<Node>) -> Node {
        Node { kind: kind.into(), children, ..Default::default() }
    }
    fn view(nodes: Vec<Node>) -> View {
        View { nodes, ..Default::default() }
    }

    #[test]
    fn only_the_first_frame_of_a_new_screenshot_window_requests_a_picture() {
        for (host, id, snapshot, restarted, asks) in [
            (Foundation::Capture, 1, false, false, true),
            (Foundation::Capture, 1, true, false, false),
            (Foundation::Capture, 1, false, true, false),
            (Foundation::Capture, 2, true, true, false),
            (Foundation::Capture, 2, false, true, true),
            (Foundation::None, 1, false, false, false),
        ] {
            let mut platform = Platform::default();
            platform.opening(host, id, snapshot, restarted);
            assert_eq!(platform.take_capture_request(), asks);
            assert!(!platform.take_capture_request());
        }
    }

    #[test]
    fn the_host_must_match_and_no_parent_can_capture_an_action() {
        let folder = || node("FolderView", vec![]);
        let panel = || node("Panel", vec![folder()]);
        assert!(slot(&view(vec![panel()]), Foundation::Files).is_some());
        assert!(slot(&view(vec![panel()]), Foundation::None).is_none());
        assert!(slot(&view(vec![panel()]), Foundation::Activity).is_none());
        for kind in ["press", "context", "drag"] {
            let mut owner = panel();
            owner.callbacks.insert(kind.into(), 1);
            assert!(slot(&view(vec![owner]), Foundation::Files).is_none());
        }
        let mut hidden = panel();
        hidden.props.insert("away".into(), Value::Bool(true));
        assert!(slot(&view(vec![hidden]), Foundation::Files).is_none());
        let terminal = || node("TerminalLayout", vec![]);
        assert!(slot(&view(vec![terminal()]), Foundation::Rex).is_some());
        assert!(slot(&view(vec![terminal()]), Foundation::None).is_none());
        assert!(slot(&view(vec![terminal(), terminal()]), Foundation::Rex).is_none());
        assert!(slot(&view(vec![node("Button", vec![terminal()])]), Foundation::Rex).is_none());
        let screen = || node("CapturePreview", vec![]);
        let actions = || node("CaptureActions", vec![]);
        assert!(slot(&view(vec![screen(), actions(), actions()]), Foundation::Capture).is_none());
        assert!(slot(&view(vec![screen(), actions()]), Foundation::Capture).is_some());
        assert!(slot(&view(vec![node("VolumePicker", vec![]), node("UsageMap", vec![])]), Foundation::Storage).is_none());
    }
}
