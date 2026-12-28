//! Bind live terminal surfaces to the controls described by the app.
//! Only navigation and available operations cross back into the VM.

use super::*;

#[derive(Default)]
pub(super) struct Presentation {
    pub navigator: Option<navigation_rail::Navigator>,
    pub panes: WorkspaceArea,
    pub status_parts: Option<status_parts::StatusParts>,
    pub menus: Arc<[menu_provider::WorkspaceMenu]>,
    pub last_host_tools: host_tools::Reported,
    pub toolbar_hover: bool,
    pub toolbar_reveal: u64,
    pub toolbar_visible: bool,
    pub pinned: Option<PinnedWorkspace>,
    pub groups: workspace_actions::Groups,
    pub last: Option<workspace_actions::LastTab>,
    pub hovered: bool,
    pub ghost: bool,
    pub waiting_for_tab: bool,
    pub presented_on: Option<olo_rex_client::ControlClient>,
    pub last_navigation: Option<&'static str>,
    pub(super) guide: onboarding::Guide,
    pub waiting: Option<(&'static str, tokio::sync::oneshot::Sender<()>)>,
}

#[derive(Clone, Copy)]
pub enum TerminalSheet {
    Appearance,
    Shortcuts,
    Agents,
    Migration,
    Devices,
    Host(&'static str, &'static str),
}

impl TerminalSheet {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "appearance" => Self::Appearance,
            "shortcuts" => Self::Shortcuts,
            "agents" => Self::Agents,
            "migration" => Self::Migration,
            "devices" => Self::Devices,
            _ => return host_tools::named(name).map(|(id, title)| Self::Host(id, title)),
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Host(_, title) => title,
            Self::Appearance => "Appearance…",
            Self::Shortcuts => "Shortcuts…",
            Self::Agents => "Set Up Coding Agents…",
            Self::Migration => "Import Settings…",
            Self::Devices => "Pair a Device…",
        }
    }
}

pub struct TerminalLayout {
    pub navigator: Option<navigation_rail::Navigator>,
    pub panes: WorkspaceArea,
    pub status: Option<status_parts::StatusParts>,
    pub menus: Vec<menu_provider::WorkspaceMenu>,
}

pub struct TerminalSurface(Child<RexWindow>);

impl TerminalSurface {
    pub fn new(cx: &mut WindowCx, saved: Option<&str>, request: Option<crate::NewWorkspace>) -> Self {
        let id = next_win_id();
        let (restored, opened) = match request {
            Some(request) => (request.state, request.opened),
            None => (saved.and_then(|s| serde_json::from_str(s).ok()), None),
        };
        let child = cx.new_view(move |cx| {
            let workspace = RexWindow::new_workspace(id, restored, cx);
            let selection = WorkspaceSelection { pinned: workspace.presentation.pinned.clone(), ..Default::default() };
            wins().map.insert(id, WinSlot { role: WinRole::Workspace, handle: cx.view_handle(), selection });
            workspace
        });
        let active = cx.is_window_active();
        child.update(cx, |p, cx| {
            p.mount_presentation(cx);
            p.window_activated(active, cx);
        });
        if let Some(sender) = opened {
            cx.on_next_frame(move |_| {
                if wins().map.contains_key(&id) {
                    let _ = sender.send(id.0);
                }
            });
        }
        Self(child)
    }

    pub fn subscribe<V: View>(&self, cx: &mut olo_kit::Cx<V>, change: impl Fn(&mut V, &String, &mut olo_kit::Cx<V>) + 'static) {
        cx.subscribe(&self.0, change);
    }

    pub fn element(&self) -> Element {
        self.0.element()
    }

    pub fn menus(&self, cx: &mut WindowCx) -> Vec<Menu> {
        self.0.update(cx, |p, _| p.build_menu_bar())
    }

    pub fn configure(&self, navigation: &str, setup: &str, layout: TerminalLayout, cx: &mut WindowCx) {
        self.0.update(cx, |p, cx| {
            if crate::alternate::profile().is_some() {
                let current = p.presentation.guide.accepts(p);
                p.presentation.guide.frame(setup, current, cx);
            }
            if p.presentation.waiting.as_ref().is_some_and(|(step, _)| *step == setup)
                && let Some((_, sender)) = p.presentation.waiting.take()
            {
                cx.on_next_frame(move |_| {
                    let _ = sender.send(());
                });
            }
            let TerminalLayout { navigator, panes, status, menus } = layout;
            let navigation = if navigation == "focus" || navigator.is_none() { "focus" } else { navigator.as_ref().and_then(|n| n.mode()).unwrap_or(navigation) };
            if p.presentation.navigator != navigator || p.presentation.panes != panes || p.presentation.status_parts != status || p.presentation.menus.as_ref() != menus.as_slice() {
                p.presentation.navigator = navigator;
                p.presentation.panes = panes;
                p.presentation.status_parts = status;
                p.presentation.menus = menus.into();
                cx.invalidate();
            }
            if p.presentation.pinned.is_some() || p.presentation.last_navigation == Some(navigation) {
                return;
            }
            match navigation {
                "focus" => {
                    p.side_pane.set_collapsed(true);
                    p.side_pane.show_rest();
                    p.focus.focus(cx);
                    cx.invalidate();
                }
                "sessions" => p.local_action("app.view_sessions", cx),
                "activity" => p.local_action("app.view_activity", cx),
                _ => {}
            }
        })
    }

    pub fn open_sheet(&self, sheet: TerminalSheet, cx: &mut WindowCx) {
        self.0.update(cx, |p, cx| {
            let result = match sheet {
                TerminalSheet::Host(id, _) => return p.open_host_tool(id, cx),
                TerminalSheet::Appearance => preferences::open(Some("client.setting.interface.appearance.style")),
                TerminalSheet::Shortcuts => return p.execute_action("client.shortcuts.edit", None, cx),
                TerminalSheet::Agents => migration::agents(),
                TerminalSheet::Migration => migration::open(),
                TerminalSheet::Devices => return p.execute_action("client.pair_device", None, cx),
            };
            if let Err(error) = result {
                Feedback::start(p.id).problem(sheet.title(), error);
            }
        });
    }

    pub fn command(&self, cmd: &str, cx: &mut WindowCx) -> bool {
        self.0.update(cx, |p, cx| p.command(cmd, cx))
    }

    pub fn active(&self, active: bool, cx: &mut WindowCx) {
        self.0.update(cx, |p, cx| p.window_activated(active, cx));
    }

    pub fn close(&self, cx: &mut WindowCx) {
        self.0.update(cx, |p, cx| p.window_closing(cx));
    }

    pub fn drop_over(&self, offer: Option<&DropOffer>, at: Point<Pixels>, cx: &mut WindowCx) -> Option<DropAccept> {
        self.0.update(cx, |p, cx| p.drop_over(offer, at, cx))
    }

    pub fn dropped(&self, files: Dropped, cx: &mut WindowCx) {
        self.0.update(cx, |p, cx| p.dropped(files, cx));
    }

    pub fn snapshot(&self, cx: &WindowCx) -> Option<String> {
        self.0.read(cx).workspace_state(cx)
    }

    pub fn prepare_upgrade(&self, cx: &mut WindowCx) {
        self.0.update(cx, |p, cx| p.release_screen(cx));
    }
}

impl RexWindow {
    pub(super) fn report_navigation(&mut self, cx: &mut olo_kit::Cx<Self>) {
        self.report_host_tools(cx);
        let mode = if self.side_pane.collapsed() {
            "focus"
        } else if the_hub().state.lock().unwrap_or_else(|e| e.into_inner()).settings.sidebar_mode == SidebarMode::Sessions {
            "sessions"
        } else {
            "activity"
        };
        if self.presentation.last_navigation.replace(mode) != Some(mode) {
            cx.emit(mode.to_owned());
        }
    }
}

impl RexWindow {
    pub(super) fn reveal_toolbar(&mut self, cx: &mut olo_kit::Cx<Self>) -> ProviderRun {
        if self.presentation.pinned.is_some() || !self.presentation.panes.has_tabs() || self.active_session.is_none() {
            return ProviderRun::refused("Open a session with a tab bar first.");
        }
        self.presentation.toolbar_reveal = self.presentation.toolbar_reveal.wrapping_add(1);
        self.presentation.toolbar_visible = true;
        let generation = self.presentation.toolbar_reveal;
        cx.after_do(Duration::from_secs(3), move |v, cx| {
            if v.presentation.toolbar_reveal == generation {
                v.presentation.toolbar_visible = false;
                cx.invalidate();
            }
        });
        cx.invalidate();
        ProviderRun::done(Value::Null)
    }

    // A transient strip floats over the terminal. Moving the pointer
    // across the edge never sends a resize to a remote process.
    pub(super) fn transient_strip(&self, strip: Element, side: bool, hover: bool, shown: bool, cx: &olo_kit::Cx<Self>) -> Element {
        let mut region = div().absolute().top(px(0.)).hover_key("rex-transient-tabs").on_hover(cx.listener(move |v: &mut Self, inside: &bool, cx| {
            if v.presentation.toolbar_hover != *inside {
                v.presentation.toolbar_hover = *inside;
                if hover || shown {
                    cx.invalidate();
                }
            }
        }));
        if side {
            region = region.h_full().w(px(if shown { widgets::STRIP_SIDE_WIDTH } else { m::TIGHT }));
            region = if self.presentation.panes.right_tabs(&crate::settings::otalk::current()) { region.right(px(0.)) } else { region.left(px(0.)) };
        } else {
            region = region.left(px(0.)).w_full().h(px(if shown { widgets::STRIP_HEIGHT } else { m::TIGHT }));
        }
        if shown { region.occlude().child(strip) } else { region }
    }
}
