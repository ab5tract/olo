//! The app chooses the order and controls. Rex fills them from the
//! current session and keeps every block ID and callback on this side.

use super::*;
use crate::settings::otalk::SettingsModel;
use olo_rex_client::SessionView;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneControl {
    TabStrip { new_tab: bool, child_tabs: bool, icons: bool, orientation: String },
    Breadcrumbs,
    FindBar,
    PaneGrid { actions: Vec<String>, empty: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Tabs,
    Breadcrumbs,
    Find,
    Panes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Orientation {
    Preference,
    Above,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tabs {
    new_tab: bool,
    child_tabs: bool,
    icons: bool,
    orientation: Orientation,
}

impl Default for Tabs {
    fn default() -> Self {
        Self { new_tab: true, child_tabs: true, icons: true, orientation: Orientation::Preference }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderAction {
    Right,
    Down,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PaneButtons([Option<HeaderAction>; 3]);

impl Default for PaneButtons {
    fn default() -> Self {
        Self([Some(HeaderAction::Right), Some(HeaderAction::Down), Some(HeaderAction::Close)])
    }
}

impl PaneButtons {
    fn parse(actions: &[String]) -> Result<Self, String> {
        let mut buttons = [None; 3];
        for (i, name) in actions.iter().enumerate() {
            let action = match name.as_str() {
                "pane.split.right" => HeaderAction::Right,
                "pane.split.down" => HeaderAction::Down,
                "pane.close" => HeaderAction::Close,
                _ => return Err("PaneGrid accepts pane.split.right, pane.split.down and pane.close.".into()),
            };
            if buttons.contains(&Some(action)) {
                return Err("Use each PaneGrid action once.".into());
            }
            buttons[i] = Some(action);
        }
        Ok(Self(buttons))
    }

    fn visible(self, width: f32) -> impl Iterator<Item = HeaderAction> {
        self.0.into_iter().flatten().filter(move |a| match a {
            HeaderAction::Right | HeaderAction::Down => width >= 230.,
            HeaderAction::Close => width >= split_fit::WITH_CLOSE,
        })
    }

    pub(super) fn append(self, mut bar: Element, bk: &BlockKey, width: f32, focused: bool, window: WinId) -> Element {
        for action in self.visible(width) {
            let (title, glyph, key) = match action {
                HeaderAction::Right => ("Split Right", Glyph::SplitRight, "split-right"),
                HeaderAction::Down => ("Split Down", Glyph::SplitDown, "split-down"),
                HeaderAction::Close => ("Close Pane", Glyph::Close, "close-pane"),
            };
            let target = bk.clone();
            let button = GlyphButton::new(title, glyph).id(format!("rex-{key}-{}", bk.block_id)).quiet(!focused).on_click(move |_, _| match action {
                HeaderAction::Right | HeaderAction::Down => {
                    let direction = if action == HeaderAction::Right { "right" } else { "down" };
                    the_hub().split_pane(&target.host_key, &target.session_id, &target.block_id, direction, None);
                }
                HeaderAction::Close => workspace_actions::close_target(window, &target.host_key, &target.session_id, None, Some(&target.block_id)),
            });
            bar = bar.child(button);
        }
        bar
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Empty {
    NewTab,
    NewSession,
    None,
}

/// Parsed once per recipe change. The terminal can repaint without
/// reparsing action names or consulting the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkspaceArea {
    rows: [Option<Row>; 4],
    tabs: Option<Tabs>,
    buttons: PaneButtons,
    empty: Empty,
}

impl Default for WorkspaceArea {
    fn default() -> Self {
        Self { rows: [Some(Row::Tabs), Some(Row::Breadcrumbs), Some(Row::Find), Some(Row::Panes)], tabs: Some(Tabs::default()), buttons: PaneButtons::default(), empty: Empty::NewTab }
    }
}

impl WorkspaceArea {
    pub fn new(parts: Vec<PaneControl>) -> Result<Self, String> {
        let mut area = Self { tabs: None, rows: [None; 4], ..Self::default() };
        for (index, part) in parts.into_iter().enumerate() {
            let row = match part {
                PaneControl::TabStrip { new_tab, child_tabs, icons, orientation } => {
                    let orientation = match orientation.as_str() {
                        "" | "preference" => Orientation::Preference,
                        "above" => Orientation::Above,
                        "left" => Orientation::Left,
                        "right" => Orientation::Right,
                        _ => return Err("Use preference, above, left or right for the tab strip.".into()),
                    };
                    area.tabs = Some(Tabs { new_tab, child_tabs, icons, orientation });
                    Row::Tabs
                }
                PaneControl::Breadcrumbs => Row::Breadcrumbs,
                PaneControl::FindBar => Row::Find,
                PaneControl::PaneGrid { actions, empty } => {
                    area.buttons = PaneButtons::parse(&actions)?;
                    area.empty = match empty.as_str() {
                        "" | "client.tab.new" => Empty::NewTab,
                        "session.new" => Empty::NewSession,
                        "none" => Empty::None,
                        _ => return Err("For an empty PaneGrid, use client.tab.new, session.new or none.".into()),
                    };
                    Row::Panes
                }
            };
            if area.rows.contains(&Some(row)) {
                return Err("Use each WorkspaceArea control once.".into());
            }
            area.rows[index] = Some(row);
        }
        if [Row::Breadcrumbs, Row::Find, Row::Panes].iter().any(|r| !area.rows.contains(&Some(*r))) {
            return Err("WorkspaceArea needs Breadcrumbs, FindBar and PaneGrid.".into());
        }
        Ok(area)
    }

    pub(super) fn has_tabs(self) -> bool {
        self.tabs.is_some()
    }

    fn orientation(self, native: ToolbarLayout, settings: Option<&SettingsModel>) -> Orientation {
        let Some(tabs) = self.tabs else { return Orientation::Above };
        if let Some(model) = settings {
            if tabs.orientation != Orientation::Preference && crate::settings::otalk::SETTINGS.iter().find(|s| s.id == "client.setting.interface.toolbar.layout").is_some_and(|s| model.at_default(s)) {
                return tabs.orientation;
            }
            if model.right_tabs() {
                return Orientation::Right;
            }
        }
        if native == ToolbarLayout::Side { Orientation::Left } else { Orientation::Above }
    }

    pub(super) fn right_tabs(self, settings: &SettingsModel) -> bool {
        self.orientation(ToolbarLayout::Above, Some(settings)) == Orientation::Right
    }

    pub(super) fn empty_action(self) -> Option<(&'static str, &'static str)> {
        match self.empty {
            Empty::NewTab => Some(("New Terminal", "window.new")),
            Empty::NewSession => Some(("New Session", "session.new")),
            Empty::None => None,
        }
    }

    pub(super) fn install_buttons(self, child: Option<&Child<PanesView>>, cx: &mut olo_kit::Cx<RexWindow>) {
        let buttons = cx.window_state::<PaneButtons>();
        if *buttons != self.buttons {
            *buttons = self.buttons;
            if let Some(child) = child {
                child.update(cx, |_, cx| cx.invalidate());
            }
        }
    }

    fn strip(self, pinned: bool, hide: &str, hover: bool, reveal: bool) -> Option<Tabs> {
        self.tabs.filter(|_| !pinned && (hide == "always_show" || hover || reveal))
    }
}

// Only a docked strip consumes space. A strip shown on hover floats
// above the grid so the terminal keeps its row and column counts.
const SIDE_WIDTH: f32 = 196.;

pub(super) struct PaneFrame {
    rows: [Option<Row>; 4],
    position: Orientation,
    strip: Option<Element>,
    overlay: Option<Element>,
    pub(super) crumbs: Option<Element>,
}

impl PaneFrame {
    pub(super) fn side(&self) -> bool {
        self.strip.is_some() && matches!(self.position, Orientation::Left | Orientation::Right)
    }

    pub(super) fn width(&self, available: f32) -> f32 {
        (available - if self.side() { SIDE_WIDTH } else { 0. }).max(200.)
    }

    pub(super) fn strip_height(&self) -> f32 {
        if self.strip.is_some() && !self.side() { widgets::STRIP_HEIGHT } else { 0. }
    }

    pub(super) fn compose(mut self, mut find: Option<Element>, panes: Element) -> Element {
        let mut panes = Some(panes);
        let rail = if self.side() { self.strip.take() } else { None };
        let column = div().flex_1().min_w_0().min_h_0().flex().flex_col();
        let mut column = if rail.is_none() { column.relative() } else { column };
        for row in self.rows.into_iter().flatten() {
            column = column.children(match row {
                Row::Tabs => self.strip.take(),
                Row::Breadcrumbs => self.crumbs.take(),
                Row::Find => find.take(),
                Row::Panes => panes.take(),
            });
        }
        let center = match rail {
            None => column,
            Some(strip) => {
                let row = div().relative().flex_1().min_w_0().min_h_0().flex().flex_row();
                if self.position == Orientation::Right { row.child(column).child(strip) } else { row.child(strip).child(column) }
            }
        };
        center.children(self.overlay)
    }
}

impl RexWindow {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pane_frame(
        &self,
        session: Option<&(String, SessionView)>,
        show_path: bool,
        width: f32,
        settings: &Settings,
        active_theme: &TerminalTheme,
        preferences: Option<&SettingsModel>,
        cx: &mut olo_kit::Cx<Self>,
    ) -> PaneFrame {
        let area = self.presentation.panes;
        area.install_buttons(self.panes_view.as_ref(), cx);
        let position = area.orientation(settings.toolbar_layout, preferences);
        let side = matches!(position, Orientation::Left | Orientation::Right);
        let hide = preferences.map_or("always_show", |m| m.text("client.setting.interface.toolbar.auto_hide_toolbar"));
        let hover = hide == "on_hover";
        let temporary = hide != "always_show";
        let reveal = self.presentation.toolbar_visible || hover && self.presentation.toolbar_hover;
        let mut frame = PaneFrame { rows: area.rows, position, strip: None, overlay: None, crumbs: None };
        let Some((host, session)) = session else { return frame };
        let tabs = area.strip(self.presentation.pinned.is_some(), hide, hover, reveal);
        let strip = tabs.and_then(|options| self.session_strip(options, host, session, active_theme, preferences, cx));
        if show_path {
            let rail = if side && !temporary && strip.is_some() { SIDE_WIDTH } else { 0. };
            frame.crumbs = self.child_crumbs(host, session, (width - rail).max(200.), cx);
        }
        let Some(strip) = strip else { return frame };
        let multiple = session.active_window().or_else(|| session.windows.first()).is_some_and(|w| w.all_blocks().count() > 1 || crate::workspace::zoomed(w));
        let (ground, ink) = if (multiple && settings.pane_header_behavior != BarBehavior::Hidden) || frame.crumbs.is_some() {
            let look = theme::palette();
            let bars = preferences.map(preferences::appearance::Bars::new).unwrap_or_default();
            (style::c(bars.ground(&look)), style::c(look.panel_text))
        } else {
            (hsla(active_theme.background), hsla(active_theme.foreground))
        };
        let strip = strip.content(ground, ink);
        let element = if side {
            let width = if temporary { widgets::STRIP_SIDE_WIDTH } else { SIDE_WIDTH };
            div().w(px(width)).h_full().flex_shrink_0().child(strip.side())
        } else {
            let fill = preferences.is_some_and(|model| model.flag("client.setting.interface.tab_behavior.fill"));
            let strip = if fill { strip.fill_row(true) } else { strip.max_tab_width(220.) };
            div().w_full().h(px(widgets::STRIP_HEIGHT)).flex_shrink_0().child(strip)
        };
        if temporary {
            frame.overlay = Some(self.transient_strip(element, side, hover, reveal, cx));
        } else {
            frame.strip = Some(element);
        }
        frame
    }

    fn session_strip(&self, tabs: Tabs, hk: &str, sess: &SessionView, active_theme: &TerminalTheme, preferences: Option<&SettingsModel>, cx: &olo_kit::Cx<Self>) -> Option<TabStrip> {
        let hub = the_hub().clone();
        let mut strip_tabs = Vec::new();
        let tab_icons = preferences.filter(|_| tabs.icons).map(|model| preferences::appearance::TabIcons::new(model, active_theme));
        let mut extra_icons = Vec::new();
        let mut top_ids: Vec<String> = Vec::new();
        // Selecting a parent returns to the last child shown under it.
        let mut shown_ids: Vec<String> = Vec::new();
        let mut active_tab_idx = 0usize;
        {
            let marks = quick_terminal::markers(hk, &sess.session_id);
            let st = hub.state.lock().unwrap_or_else(|e| e.into_inner());
            let names = crate::hub::session_tab_names(&st, hk, sess);
            let (live, top_indices) = top_level_window_indices(&st.subagents, hk, sess);
            let active_raw_id = sess.active_window_id.as_deref().or_else(|| sess.windows.first().map(|w| w.window_id.as_str()));
            let active_root_id = active_raw_id.map(|id| st.subagents.root_ancestor(hk, &sess.session_id, id, &live));
            let active_is_child = active_raw_id.is_some_and(|raw| active_root_id.as_deref() != Some(raw));

            for (strip_idx, &w_idx) in top_indices.iter().enumerate() {
                let w = &sess.windows[w_idx];
                top_ids.push(w.window_id.clone());
                shown_ids.push(self.tab_to_show(&st, hk, sess, &w.window_id, &live));
                let is_active_root = active_root_id.as_deref() == Some(w.window_id.as_str());
                if is_active_root {
                    active_tab_idx = strip_idx;
                }
                let descendants = st.subagents.descendants_tree(hk, &sess.session_id, &w.window_id, &live);
                let children_count = if tabs.child_tabs { descendants.len() } else { 0 };
                let child_active = tabs.child_tabs && is_active_root && active_is_child;

                let mut tab_act = AgentActivity::Idle;
                let mut tab_unread: Option<Option<Instant>> = None;
                let mut tab_help = crate::agent::Help::default();
                let mut first = (false, false);
                let mut panes = Vec::new();
                let mut hidden = 0;
                let mut accum_block = |bk: BlockKey, position: Option<usize>| {
                    let h = crate::hub::help_of(&bk);
                    tab_help.keep_going |= h.keep_going;
                    tab_help.auto_approve |= h.auto_approve;
                    if let Some(br) = st.blocks.get(&bk) {
                        let g = br.lock().unwrap_or_else(|e| e.into_inner());
                        let activity = g.display_activity();
                        let show = preferences.as_ref().is_none_or(|model| model.signals(Some(activity)).tab);
                        if let (Some(icons), Some(i)) = (tab_icons, position) {
                            let focused = w.focused_block_id.as_ref().map_or(i == 0, |id| *id == bk.block_id);
                            if i == 0 {
                                first = (focused, g.runs_agent());
                            } else if i < icons.limit {
                                panes.push(icons.icon(is_active_root, focused, g.runs_agent(), if show { activity } else { AgentActivity::Idle }, h));
                            } else {
                                hidden += 1;
                            }
                        }
                        if !show {
                            return;
                        }
                        if g.unread {
                            tab_unread = Some(None);
                        } else if let Some(cleared) = g.unread_cleared_at
                            && tab_unread.is_none()
                        {
                            tab_unread = Some(Some(cleared));
                        }
                        tab_act = higher_activity(tab_act, activity);
                    }
                };
                for (i, b) in w.all_blocks().enumerate() {
                    accum_block(BlockKey { host_key: hk.to_owned(), session_id: sess.session_id.clone(), block_id: b.block_id.clone() }, Some(i));
                }
                for row in &descendants {
                    accum_block(BlockKey { host_key: hk.to_owned(), session_id: sess.session_id.clone(), block_id: row.entry.block_id.clone() }, None);
                }
                if !panes.is_empty() || hidden > 0 {
                    extra_icons.push((strip_idx, panes, hidden));
                }
                let label = names.get(w_idx).cloned().unwrap_or_default();
                // A waiting or error badge needs the space normally used by the loop.
                let icon_help = if matches!(tab_act, AgentActivity::Blocked | AgentActivity::Error) { crate::agent::Help { keep_going: false, ..tab_help.clone() } } else { tab_help.clone() };
                let icon_fn: Option<widgets::strip::PaintFn> = if !tabs.icons {
                    None
                } else if let Some(icons) = tab_icons {
                    Some(icons.icon(is_active_root, first.0, first.1, tab_act, icon_help))
                } else {
                    Some(Rc::new(move |g: &mut Painter, r: Bounds<Pixels>| paint_activity_icon(g, r, tab_act, &icon_help)))
                };
                let what = match tab_act {
                    AgentActivity::Blocked => Some(olo_kit::words::tr("Waiting for approval").to_string()),
                    AgentActivity::Working => Some(olo_kit::words::tr("Working").to_string()),
                    AgentActivity::Error => Some(olo_kit::words::tr("Error").to_string()),
                    AgentActivity::Done => Some(olo_kit::words::tr("Done").to_string()),
                    AgentActivity::Idle => None,
                };
                let words: Vec<String> = [what, help_words(&tab_help)].into_iter().flatten().collect();
                strip_tabs.push(StripTab {
                    label: label.into(),
                    faded: marks.get(&w.window_id).map(|reason| (*reason).into()),
                    icon: icon_fn,
                    status: (!words.is_empty()).then(|| words.join("; ").into()),
                    unread: tab_unread,
                    children_count,
                    child_active,
                    ..Default::default()
                });
            }
        }
        if strip_tabs.is_empty() {
            return None;
        }
        let win_id = self.id;
        let (hk, sid) = (hk.to_owned(), sess.session_id.clone());
        let ids = top_ids;
        let mut strip = TabStrip::new("rex-tabs", strip_tabs, active_tab_idx).tree_open(self.open_tree_tab).in_window(cx.surface_id()).on_action(cx.msg_with(move |act: &StripAction| {
            match act {
                StripAction::Select(i) => {
                    crate::activity_watch::close_viewer();
                    if let Some(id) = shown_ids.get(*i)
                        && !quick_terminal::reveal_tab(win_id, &hk, &sid, id)
                    {
                        hub.select_window(&hk, &sid, id);
                    }
                }
                StripAction::Close(i) => {
                    if let Some(id) = ids.get(*i) {
                        workspace_actions::close_target(win_id, &hk, &sid, Some(id), None);
                    }
                }
                StripAction::New => request_new_tab(&hub, win_id, &hk, &sid),
                StripAction::TearOff { tab, .. } if crate::alternate::profile().is_some() => {
                    if let Some(id) = ids.get(*tab) {
                        quick_terminal::detach(win_id, &hk, &sid, id, true).local(win_id);
                    }
                }
                StripAction::Menu(i, at) => return WinMsg::TabMenu(*i, *at),
                StripAction::TreeMenu(i, bounds) => return WinMsg::TabTreeMenu(*i, *bounds),
                StripAction::Move { from, to, .. } => {
                    if let Some(before) = crate::hub::moved_before(&ids, *from, *to) {
                        hub.move_window(&hk, &sid, &ids[*from], before);
                    }
                }
                _ => return WinMsg::Redraw,
            }
            WinMsg::TabChanged
        }));
        for (index, icons, hidden) in extra_icons {
            strip = strip.extra_icons(index, icons, hidden);
        }
        Some(if tabs.new_tab { strip } else { strip.no_new_tab() })
    }

    fn child_crumbs(&self, hk: &str, sess: &SessionView, width: f32, cx: &mut olo_kit::Cx<Self>) -> Option<Element> {
        let hub = the_hub();
        let active_wid = sess.active_window_id.as_deref()?;
        let info = {
            let st = hub.state.lock().unwrap_or_else(|e| e.into_inner());
            let live: HashSet<String> = sess.windows.iter().map(|w| w.window_id.clone()).collect();
            st.subagents.by_window(hk, &sess.session_id, active_wid).filter(|_| st.subagents.is_child_window(hk, &sess.session_id, active_wid, &live)).map(|entry| {
                let names = crate::hub::session_tab_names(&st, hk, sess);
                let mut chain: Vec<(String, String)> = Vec::new();
                let mut cur = entry.parent_window_id.clone();
                let mut seen = HashSet::new();
                seen.insert(entry.window_id.clone());
                while seen.insert(cur.clone()) {
                    if let Some(sub) = st.subagents.by_window(hk, &sess.session_id, &cur) {
                        let next = sub.parent_window_id.clone();
                        let t = sub.display_title();
                        chain.push((cur.clone(), t));
                        if live.contains(&next) {
                            cur = next;
                            continue;
                        }
                        break;
                    } else if let Some(widx) = sess.windows.iter().position(|w| w.window_id == cur) {
                        let t = names.get(widx).cloned().unwrap_or_else(|| "Tab".into());
                        chain.push((cur.clone(), t));
                        break;
                    } else {
                        break;
                    }
                }
                chain.reverse();
                let bk = BlockKey { host_key: hk.to_owned(), session_id: sess.session_id.clone(), block_id: entry.block_id.clone() };
                let (act, running) = st
                    .blocks
                    .get(&bk)
                    .map(|br| {
                        let g = br.lock().unwrap_or_else(|e| e.into_inner());
                        (g.agent_activity, g.runs_agent() || g.agent_activity != AgentActivity::Idle)
                    })
                    .unwrap_or((AgentActivity::Idle, false));
                // The header shows what the selected child is running.
                let held = st.made_tab_holds(&bk, entry).1;
                (hk.to_owned(), sess.session_id.clone(), chain, entry.clone(), act, running, held)
            })
        };
        info.map(|(host, session, ancestors, entry, act, running, held)| render_child_breadcrumb_header(host, session, ancestors, entry, held, act, running, width, cx))
    }

    pub(super) fn pane_find_bar(&mut self, tr_active: Option<&Arc<Mutex<crate::activity_watch::TranscriptSession>>>, cx: &mut olo_kit::Cx<Self>) -> (Option<Element>, Option<Element>) {
        let hub = the_hub();
        let focused_bk_for_find = if self.find_open { self.focused_block_key() } else { None };
        if self.find_open
            && let Some(ff) = &self.find_field
        {
            let query = ff.read(cx).text().to_owned();
            if let Some(tr) = tr_active {
                let (total, sel) = {
                    let g = tr.lock().unwrap_or_else(|e| e.into_inner());
                    (g.matches.len(), g.match_idx)
                };
                let said = find_said(&query, total, sel, None);
                (Some(crate::transcript_view::render_transcript_find_bar(cx, ff, said, total > 0, cx.msg_with(|back: &bool| WinMsg::FindStep(*back)), cx.msg_with(|_: &()| WinMsg::FindClose))), None)
            } else {
                let (total, sel, finding) = focused_bk_for_find
                    .and_then(|bk| {
                        let st = hub.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.blocks.get(&bk).map(|br| {
                            let g = br.lock().unwrap_or_else(|e| e.into_inner());
                            (g.search.total_matches(), g.search.selected_index(), g.finding)
                        })
                    })
                    .unwrap_or((0, None, false));
                let said = if finding { "Searching…".into() } else { find_said(&query, total, sel, None) };
                (None, Some(find_bar(cx, ff, said, total > 0, cx.msg_with(|back: &bool| WinMsg::FindStep(*back)), cx.msg_with(|_: &()| WinMsg::FindClose))))
            }
        } else {
            (None, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tabs(orientation: &str) -> PaneControl {
        PaneControl::TabStrip { new_tab: true, child_tabs: true, icons: true, orientation: orientation.into() }
    }

    fn grid(names: &[&str], empty: &str) -> PaneControl {
        PaneControl::PaneGrid { actions: names.iter().map(|s| s.to_string()).collect(), empty: empty.into() }
    }

    fn area(strip: Option<PaneControl>) -> WorkspaceArea {
        let mut parts: Vec<_> = strip.into_iter().collect();
        parts.extend([PaneControl::Breadcrumbs, PaneControl::FindBar, grid(&["pane.split.right", "pane.split.down", "pane.close"], "client.tab.new")]);
        WorkspaceArea::new(parts).unwrap()
    }

    #[test]
    fn a_workspace_without_tabs_reserves_no_rail_or_hover_region() {
        let native = area(Some(tabs("preference")));
        assert_eq!(native, WorkspaceArea::default());
        let focus = area(None);
        assert!(!focus.has_tabs());
        assert_eq!(focus.orientation(ToolbarLayout::Side, None), Orientation::Above);
        for hide in ["always_show", "on_hover", "hidden"] {
            assert_eq!(focus.strip(false, hide, true, true), None);
            assert_eq!(native.strip(true, hide, true, true), None);
        }
        assert_eq!(native.strip(false, "hidden", false, false), None);
        assert!(native.strip(false, "hidden", false, true).is_some());
        assert!(native.strip(false, "on_hover", true, false).is_some());
    }

    #[test]
    fn the_users_tab_side_wins_over_an_app_hint() {
        let mut settings = SettingsModel::from_native(&Settings::default());
        let preferred = area(Some(tabs("preference")));
        let suggested = area(Some(tabs("right")));
        assert!(!preferred.right_tabs(&settings));
        assert!(suggested.right_tabs(&settings));
        settings.apply("client.setting.interface.toolbar.layout", &json!({"value":"left"})).unwrap();
        assert!(!suggested.right_tabs(&settings));
        assert_eq!(suggested.orientation(ToolbarLayout::Side, Some(&settings)), Orientation::Left);
        settings.apply("client.setting.interface.toolbar.layout", &json!({"value":"right"})).unwrap();
        assert!(preferred.right_tabs(&settings));
        assert!(area(Some(tabs("left"))).right_tabs(&settings));
    }

    #[test]
    fn source_order_and_empty_action_follow_the_recipe_even_in_compact_panes() {
        let area = WorkspaceArea::new(vec![
            PaneControl::TabStrip { new_tab: false, child_tabs: false, icons: false, orientation: "above".into() },
            PaneControl::Breadcrumbs,
            grid(&["pane.close", "pane.split.down"], "session.new"),
            PaneControl::FindBar,
        ])
        .unwrap();
        let tabs = area.tabs.unwrap();
        assert!(!tabs.new_tab && !tabs.child_tabs && !tabs.icons);
        assert_eq!(area.rows, [Some(Row::Tabs), Some(Row::Breadcrumbs), Some(Row::Panes), Some(Row::Find)]);
        assert_eq!(area.empty_action(), Some(("New Session", "session.new")));
        assert_eq!(area.buttons.visible(400.).collect::<Vec<_>>(), [HeaderAction::Close, HeaderAction::Down]);
        assert_eq!(area.buttons.visible(split_fit::WITH_CLOSE).collect::<Vec<_>>(), [HeaderAction::Close]);
        assert_eq!(area.buttons.visible(split_fit::WITH_CLOSE - 1.).count(), 0);
        let quiet = WorkspaceArea::new(vec![PaneControl::Breadcrumbs, PaneControl::FindBar, grid(&[], "none")]).unwrap();
        assert!(quiet.empty_action().is_none());
        assert_eq!(quiet.buttons.visible(500.).count(), 0);
    }

    #[test]
    fn a_recipe_cannot_redirect_header_buttons_or_launch_an_arbitrary_command() {
        for invalid in [grid(&["session.close"], "none"), grid(&["pane.close", "pane.close"], "none"), grid(&[], "pane.close"), grid(&[], "terminal.paste"), PaneControl::FindBar] {
            assert!(WorkspaceArea::new(vec![PaneControl::Breadcrumbs, PaneControl::FindBar, invalid]).is_err());
        }
        let valid = vec![PaneControl::Breadcrumbs, PaneControl::FindBar, grid(&[], "none")];
        for extra in [tabs("other"), tabs("left")] {
            let mut parts = valid.clone();
            if matches!(&extra, PaneControl::TabStrip { orientation, .. } if orientation == "left") {
                parts.push(tabs("above"));
            }
            parts.push(extra);
            assert!(WorkspaceArea::new(parts).is_err());
        }
        assert!(WorkspaceArea::new(vec![grid(&[], "none")]).is_err());
    }
}
