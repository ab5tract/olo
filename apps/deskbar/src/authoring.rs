//! A menu belongs to the windows that were there when it opened. A
//! change of focus cannot redirect an edit to a different document.

use std::{
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicBool, Ordering},
};

use olo_kit::{
    app_kit::pool,
    commands::{self, InWindow},
    window_actions::Authoring,
};

use super::*;

pub(super) const CREATE: &str = "otalk-new-app";

pub(super) fn app_name(app: &str, entry: Option<&DesktopEntry>, windows: &[WindowInfo]) -> (String, Option<String>) {
    if entry.is_none() && Authoring::supports(app) {
        // A private otalk window publishes only its manifest title. The
        // custom name belongs to this window alone.
        let title = windows.iter().find(|w| w.app_id == app && !w.title.trim().is_empty()).map_or("otalk", |w| w.title.trim());
        return (Authoring::display_name(title), Some("application".into()));
    }
    olo_xdg::apps::app_name(app, entry)
}

// The compositor names a window by id. The kit names it by the program
// and its Wayland surface. Either number can be reused after a close.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Window {
    id: u64,
    pid: u32,
    surface: u32,
    app: String,
}

impl Window {
    fn of(w: &WindowInfo) -> Option<Self> {
        if !Authoring::supports(&w.app_id) || w.unplaced {
            return None;
        }
        let pid = u32::try_from(w.pid?).ok()?;
        let surface = w.surface?;
        (pid != 0 && surface != 0).then(|| Self { id: w.id, pid, surface, app: w.app_id.clone() })
    }

    fn matches(&self, w: &WindowInfo) -> bool {
        w.id == self.id && w.app_id == self.app && w.pid.and_then(|pid| u32::try_from(pid).ok()) == Some(self.pid) && w.surface == Some(self.surface) && !w.unplaced
    }

    fn present(&self, windows: &[WindowInfo]) -> bool {
        windows.iter().any(|w| self.matches(w))
    }
}

fn windows() -> Vec<WindowInfo> {
    let Ok(mut server) = Client::connect_until(Instant::now() + Duration::from_millis(400)) else { return Vec::new() };
    match server.request(&Request::ListWindows) {
        Ok(Reply::Windows { windows }) => windows,
        _ => Vec::new(),
    }
}

#[derive(Default)]
pub(super) struct Recent(Vec<Window>);

impl Recent {
    pub(super) fn observe(&mut self, windows: &[WindowInfo]) {
        self.0.retain(|w| w.present(windows));
        if let Some(w) = windows.iter().find(|w| w.focused)
            && self.0.first().is_none_or(|latest| !latest.matches(w))
            && let Some(focused) = Window::of(w)
        {
            self.0.retain(|w| w != &focused);
            self.0.insert(0, focused);
        }
    }

    fn ordered<'a>(&self, windows: impl Iterator<Item = &'a WindowInfo>) -> Vec<Window> {
        let mut selected: Vec<_> = windows.filter_map(Window::of).collect();
        selected.sort_by_key(|w| self.0.iter().position(|other| other == w).unwrap_or(usize::MAX));
        selected
    }
}

#[derive(Clone)]
pub(super) struct Target {
    window: Window,
    actions: Authoring,
    pub(super) new_window: bool,
    title: String,
}

impl Target {
    pub(super) fn append(&self, menu: Menu) -> Menu {
        self.actions.append(menu, Some(&self.title))
    }

    fn invoke(&self, command: &str) {
        if !self.window.present(&windows()) {
            return;
        }
        if command == "new-window" && self.new_window {
            let _ = commands::invoke_window(self.window.pid, self.window.surface, command);
        } else {
            self.actions.invoke(command);
        }
    }
}

#[derive(Default)]
struct Answers {
    public: Vec<Window>,
    private: Vec<Window>,
    target: Option<Target>,
}

impl Answers {
    fn read(candidates: Vec<Window>, create: bool, cancel: &AtomicBool) -> Self {
        let current = windows();
        let mut answers = Self::default();
        for candidate in candidates {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            let Some(w) = current.iter().find(|w| candidate.matches(w)) else { continue };
            if let InWindow::Done(menus) = commands::menus_window(candidate.pid, candidate.surface)
                && menus.app_id == candidate.app
            {
                answers.record(candidate, w, &menus.entries, create);
                if create && answers.target.is_some() {
                    break;
                }
            }
        }
        answers
    }

    fn record(&mut self, candidate: Window, w: &WindowInfo, entries: &[commands::Entry], create: bool) {
        if entries.is_empty() {
            self.private.push(candidate);
            return;
        }
        self.public.push(candidate.clone());
        if self.target.is_none()
            && let Some(actions) = Authoring::from_entries(candidate.pid, candidate.surface, &candidate.app, entries)
            && (!create || actions.can_create())
        {
            let new_window = entries.iter().any(|e| e.command == "new-window" && e.enabled);
            let title = w.name.as_ref().unwrap_or(&w.title).replace(['\n', '\r'], " ");
            self.target = Some(Target { window: candidate, actions, new_window, title });
        }
    }

    fn team(self, team: &mut Team, current: &[WindowInfo]) -> Option<Target> {
        // This also covers titles in Show on AirPlay. A missing reply
        // gives us no permission to show a custom name or emoji.
        for w in &mut team.windows {
            if self.public.iter().any(|window| window.matches(w) && window.present(current)) {
                w.title = w.title.replace(['\n', '\r'], " ");
                w.name = w.name.take().map(|s| s.replace(['\n', '\r'], " "));
                continue;
            }
            w.name = None;
            w.emoji = None;
            w.title = if self.private.iter().any(|window| window.matches(w)) { "Private window" } else { "Window" }.into();
        }
        self.target.filter(|t| t.window.present(current))
    }

    fn launch(self, fallback: Option<PathBuf>) -> Option<Launch> {
        // If the active app disappeared or failed to answer, do not
        // silently switch the request to a different profile.
        if self.public.is_empty() && self.private.is_empty() {
            return None;
        }
        self.target.map(Launch::Active).or_else(|| fallback.map(Launch::Pilot))
    }
}

// A slow window must not hold up the ordinary Show, Hide and Close
// commands. Give them a menu without private names if the read times out.
type Show = Box<dyn FnOnce(Answers, &mut Cx<BarView>)>;

pub(super) struct Lookup {
    stop: Arc<AtomicBool>,
    timer: olo_kit::TimerId,
    open: Show,
}

impl BarView {
    pub(super) fn cancel_lookup(&mut self, cx: &mut Cx<Self>) {
        if let Some(query) = self.lookup.take() {
            query.stop.store(true, Ordering::Release);
            cx.cancel(query.timer);
            self.open = None;
            cx.invalidate();
        }
    }

    fn finish_lookup(&mut self, token: &Arc<AtomicBool>, answers: Answers, cx: &mut Cx<Self>) {
        if self.lookup.as_ref().is_some_and(|q| Arc::ptr_eq(&q.stop, token))
            && let Some(query) = self.lookup.take()
        {
            query.stop.store(true, Ordering::Release);
            cx.cancel(query.timer);
            self.open = None;
            cx.invalidate();
            (query.open)(answers, cx);
        }
    }
}

fn lookup(cx: &mut WindowCx, view: &ViewRef<BarView>, key: String, candidates: Vec<Window>, create: bool, open: impl FnOnce(Answers, &mut Cx<BarView>) + 'static) {
    view.update(cx, move |bar, cx| {
        bar.cancel_lookup(cx);
        let stop = Arc::<AtomicBool>::default();
        let waiting = stop.clone();
        let timer = cx.after_do(Duration::from_millis(500), move |bar, cx| bar.finish_lookup(&waiting, Answers::default(), cx));
        bar.lookup = Some(Lookup { stop: stop.clone(), timer, open: Box::new(open) });
        bar.open = Some(key.into());
        cx.invalidate();
        let to = cx.doer();
        pool::run(move || {
            let answers = Answers::read(candidates, create, &stop);
            if !stop.load(Ordering::Acquire) {
                to.run(move |bar, cx| bar.finish_lookup(&stop, answers, cx));
            }
        })
        .detach();
    });
}

pub(super) fn team_menu(cx: &mut WindowCx, view: &ViewRef<BarView>, model: &Model, key: &str, r: Bounds<Pixels>, team: &Team) {
    if !Authoring::supports(team.app_id()) || team.windows.is_empty() {
        return show_team(cx, view, model, key, r, team, None);
    }
    let candidates = model.read().recent.ordered(team.windows.iter());
    let (mut team, key, model) = (team.clone(), key.to_owned(), model.clone());
    lookup(cx, view, key.clone(), candidates, false, move |answers, cx| {
        let target = answers.team(&mut team, &model.read().windows);
        let view = cx.view_ref();
        show_team(cx, &view, &model, &key, r, &team, target);
    });
}

fn show_team(cx: &mut WindowCx, view: &ViewRef<BarView>, model: &Model, key: &str, r: Bounds<Pixels>, team: &Team, target: Option<Target>) {
    let menu = model.read().team_menu(team, target.as_ref());
    let (model, team_key) = (model.clone(), team.key.clone());
    let drawn: Vec<u64> = team.windows.iter().map(|w| w.id).collect();
    open_menu(cx, view, key, r, menu, move |cmd, _| {
        if cmd.starts_with("authoring:") || (cmd == "new-window" && target.is_some()) {
            if let Some(target) = target.clone() {
                let cmd = cmd.to_owned();
                pool::run(move || target.invoke(&cmd)).detach();
            }
        } else {
            model.update(|d| d.team_command(&team_key, cmd, &drawn));
        }
    });
}

pub(super) fn pilot() -> Option<PathBuf> {
    olo_xdg::find_program("otalk").filter(|path| path.is_absolute() && path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0))
}

enum Launch {
    Active(Target),
    Pilot(PathBuf),
}

impl Launch {
    fn start(&self) {
        match self {
            Self::Active(target) => target.invoke("authoring:otalk-new-app"),
            Self::Pilot(path) if pilot().as_ref() == Some(path) => {
                if let Err(e) = olo_xdg::open::spawn(&[path.clone().into_os_string(), "new-app".into()]) {
                    tracing::warn!("launch otalk: {e}");
                }
            }
            Self::Pilot(_) => {}
        }
    }
}

fn front(model: &Model) -> (Vec<Window>, Option<PathBuf>) {
    let d = model.read();
    let app = d.focused_window().and_then(|id| d.windows.iter().find(|w| w.id == id && Authoring::supports(&w.app_id)));
    let windows = app.map_or_else(Vec::new, |active| d.recent.ordered(d.windows.iter().filter(|w| w.app_id == active.app_id)));
    (windows, d.installed.otalk.clone())
}

pub(super) fn new_app(model: &Model) -> bool {
    let (windows, fallback) = front(model);
    if windows.is_empty() && fallback.is_none() {
        return false;
    }
    pool::run(move || {
        let launch = if windows.is_empty() { fallback.map(Launch::Pilot) } else { Answers::read(windows, true, &AtomicBool::new(false)).launch(fallback) };
        if let Some(launch) = launch {
            launch.start();
        }
    })
    .detach();
    true
}

pub(super) fn olo_footer(menu: Menu, create: bool) -> Menu {
    if create { menu.separator().item("New App…", CREATE).icon("application") } else { menu }
}

pub(super) fn olo_menu(cx: &mut WindowCx, view: &ViewRef<BarView>, model: &Model, tile: Bounds<Pixels>, display: Option<String>, mode: WindowingMode) {
    let (windows, fallback) = front(model);
    if windows.is_empty() {
        return show_olo(cx, view, model, tile, display, mode, fallback.map(Launch::Pilot));
    }
    let model = model.clone();
    lookup(cx, view, "tile".into(), windows, true, move |answer, cx| {
        let launch = answer.launch(fallback);
        let view = cx.view_ref();
        show_olo(cx, &view, &model, tile, display, mode, launch);
    });
}

fn show_olo(cx: &mut WindowCx, view: &ViewRef<BarView>, model: &Model, tile: Bounds<Pixels>, display: Option<String>, mode: WindowingMode, launch: Option<Launch>) {
    let (menu, home) = model.update(|d| {
        d.menu_output = display;
        d.menu_workspace = None;
        (d.olo_menu(mode, launch.is_some()), d.home.clone())
    });
    let model = model.clone();
    let launch = launch.map(Arc::new);
    open_menu(cx, view, "tile", tile, menu, move |cmd, cx| {
        if cmd == CREATE {
            if let Some(launch) = launch.clone() {
                pool::run(move || launch.start()).detach();
            }
        } else if let Some(selection) = cmd.strip_prefix("home:") {
            home.open(selection);
        } else {
            run(&model, cmd, cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "olo.otalk.0123456789abcdef01234567";

    fn window(id: u64, title: &str) -> WindowInfo {
        serde_json::from_value(serde_json::json!({
            "id": id, "app_id": APP, "title": title, "pid": 32, "surface": 100 + id,
            "workspace": 0, "minimized": false, "focused": false
        }))
        .unwrap()
    }

    fn entry(command: &str) -> commands::Entry {
        commands::Entry { path: vec![], label: command.into(), command: command.into(), keys: None, enabled: true, checked: false }
    }

    fn team(windows: &[WindowInfo]) -> Team {
        Team { name: "Hours".into(), icon: None, key: APP.into(), windows: windows.to_vec() }
    }

    #[test]
    fn the_app_row_prefers_its_entry_then_its_own_title() {
        let mut w = window(1, "Hours");
        w.name = Some("Personal diary".into());
        let windows = [w];
        assert_eq!(app_name(APP, None, &windows), ("Hours".into(), Some("application".into())));
        let installed = DesktopEntry { name: "Timesheet".into(), icon: Some("calendar".into()), ..Default::default() };
        assert_eq!(app_name(APP, Some(&installed), &windows), ("Timesheet".into(), Some("calendar".into())));
        assert_eq!(app_name("olo.otalk.new-app", None, &windows), olo_xdg::apps::app_name("olo.otalk.new-app", None));
    }

    #[test]
    fn the_last_public_window_owns_the_rule_menu_even_after_focus_moves() {
        let mut windows = [window(1, "Today"), window(2, "Week"), window(3, "Private notes")];
        windows[2].name = Some("Personal".into());
        windows[2].emoji = Some("🔒".into());
        let mut recent = Recent::default();
        for i in [0, 1, 2] {
            windows[i].focused = true;
            recent.observe(&windows);
            windows[i].focused = false;
        }
        let mut answers = Answers::default();
        for candidate in recent.ordered(windows.iter()) {
            let w = windows.iter().find(|w| candidate.matches(w)).unwrap();
            let entries = [entry("new-window"), entry("otalk-ask"), entry("otalk-rule:week"), entry(CREATE)];
            answers.record(candidate, w, if w.id == 3 { &[] } else { &entries }, false);
        }
        let mut shown = team(&windows);
        windows[0].focused = true;
        recent.observe(&windows);
        let target = answers.team(&mut shown, &windows).unwrap();
        assert_eq!((target.actions.pid(), target.actions.surface()), (32, 102));
        assert!(target.new_window && target.actions.can_create());
        assert_eq!(shown.windows[2].title, "Private window");
        assert!(shown.windows[2].emoji.is_none() && shown.windows[2].name.is_none());
        let menu = target.append(Menu::new("Hours").item("Move All", "move")).separator().item("Close All", "close-all");
        let Some(MenuItem::Submenu(changes)) = menu.items.get(2) else { panic!("Expected Change App") };
        assert_eq!(changes.title, "Change App");
        assert!(changes.items.iter().any(|item| matches!(item, MenuItem::Submenu(s) if s.detail.as_ref().is_some_and(|title| title == "Week"))));
        assert!(!menu.items.iter().any(|item| matches!(item, MenuItem::Action(a) if a.command.contains(CREATE))));
        assert!(matches!(menu.items.last(), Some(MenuItem::Action(a)) if a.command == "close-all"));
    }

    #[test]
    fn a_closed_or_replaced_window_cannot_receive_the_selection() {
        let original = window(1, "Week");
        let selected = Window::of(&original).unwrap();
        let mut other = window(2, "Another");
        other.surface = original.surface;
        assert!(!selected.present(&[other]));
        let mut moved = original.clone();
        moved.pid = Some(99);
        assert!(!selected.matches(&moved));
        moved = original.clone();
        moved.surface = Some(88);
        assert!(!selected.matches(&moved));
        moved = original.clone();
        moved.app_id = "olo.tracker".into();
        assert!(!selected.matches(&moved));
        assert!(Window::of(&moved).is_none());
        let mut answers = Answers::default();
        answers.record(selected, &original, &[entry("otalk-source")], false);
        let mut shown = team(&[original]);
        assert!(answers.team(&mut shown, &[]).is_none());
        assert_eq!(shown.windows[0].title, "Window");
    }

    #[test]
    fn private_and_unanswered_windows_offer_no_authoring() {
        let windows = [window(1, "Private notes"), window(2, "No reply"), window(3, "Hours · Source")];
        let mut answers = Answers::default();
        answers.record(Window::of(&windows[0]).unwrap(), &windows[0], &[], false);
        answers.record(Window::of(&windows[2]).unwrap(), &windows[2], &[entry("undo")], false);
        let mut shown = team(&windows);
        assert!(answers.team(&mut shown, &windows).is_none());
        assert_eq!(shown.windows.iter().map(|w| w.title.as_str()).collect::<Vec<_>>(), ["Private window", "Window", "Hours · Source"]);
    }

    #[test]
    fn new_app_ends_the_olo_menu_only_when_available() {
        let original = Menu::new("Olo").item("About Olo Desktop", "about");
        let menu = olo_footer(original.clone(), true);
        assert!(matches!(&menu.items[..], [MenuItem::Action(first), MenuItem::Separator, MenuItem::Action(next)] if first.command == "about" && next.command == CREATE));
        assert_eq!(olo_footer(original.clone(), false), original);
    }

    #[test]
    fn new_app_keeps_the_active_profile_and_does_not_retry_a_vanished_window() {
        let pilot = Some(PathBuf::from("/test/otalk"));
        assert!(Answers::default().launch(pilot.clone()).is_none());
        let w = window(2, "Hours");
        let mut answers = Answers::default();
        answers.record(Window::of(&w).unwrap(), &w, &[entry(CREATE)], true);
        assert!(matches!(answers.launch(pilot.clone()), Some(Launch::Active(t)) if t.window.id == 2));
        let mut private = Answers::default();
        private.record(Window::of(&w).unwrap(), &w, &[], true);
        assert!(matches!(private.launch(pilot), Some(Launch::Pilot(_))));
    }
}
