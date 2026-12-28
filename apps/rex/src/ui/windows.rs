//! Native windows are presentation only. Closing a window leaves its sessions on the server.
use super::*;
use olo_protocol::{Reply, Request};
use tokio::sync::oneshot;

#[derive(Default)]
pub(super) struct WindowRequests {
    pub(super) review: updates::Review,
    fullscreen: Option<(bool, oneshot::Sender<Value>)>,
    close: Option<oneshot::Sender<Value>>,
}

impl WindowRequests {
    fn observed(&mut self, full: bool) {
        if self.fullscreen.as_ref().is_some_and(|(wanted, tx)| *wanted == full || tx.is_closed())
            && let Some((_, tx)) = self.fullscreen.take()
        {
            let _ = tx.send(json!({"fullscreen":full}));
        }
    }

    pub(super) fn closing(&mut self) {
        self.review.cancel();
        if let Some(tx) = self.close.take() {
            let _ = tx.send(Value::Null);
        }
    }
}

fn confirmation(rx: oneshot::Receiver<Value>) -> ProviderRun {
    wait_for_window(rx, Duration::from_secs(3))
}

fn wait_for_window(rx: oneshot::Receiver<Value>, patience: Duration) -> ProviderRun {
    ProviderRun::pending(async move {
        tokio::time::timeout(patience, rx).await.map_err(|_| "The window did not confirm the change.".to_owned())?.map_err(|_| "The window closed before confirming the change.".to_owned())
    })
}

impl RexWindow {
    pub(super) fn observe_window_state(&mut self, cx: &WindowCx) {
        if self.window_requests.fullscreen.is_some() {
            self.window_requests.observed(cx.is_fullscreen());
        }
    }

    pub(super) fn window_action(&mut self, id: &str, cx: &mut olo_kit::Cx<Self>) -> Option<ProviderRun> {
        match id {
            "app.new_window" => {
                let state = SavedWorkspaceState {
                    active_host: self.active_host.clone(),
                    active_session: self.active_session.clone(),
                    session_index: self.session_index,
                    sidebar_collapsed: self.side_pane.collapsed(),
                    sidebar_width: self.side_pane.width(),
                    active_screen: None,
                    active_screen_tab: None,
                    went: Default::default(),
                    pinned: None,
                    groups: Default::default(),
                    host_filter: Default::default(),
                };
                if crate::alternate::profile().is_some() {
                    return Some(ProviderRun::waiting(|permit| async move {
                        permit.begin()?;
                        let id = crate::alternate::open_workspace(state).await?;
                        Ok(json!({"window_id":id}))
                    }));
                }
                let id = open_native_workspace(Some(state));
                let (tx, rx) = oneshot::channel();
                if let Some(slot) = wins().map.get(&id) {
                    slot.handle.update(move |view, _| {
                        let _ = tx.send(json!({"window_id":view.id.0}));
                    });
                }
                Some(confirmation(rx))
            }
            "client.close" => {
                if self.overlay.is_some() {
                    self.dismiss_overlay(cx);
                } else if self.find_open {
                    self.message(WinMsg::FindClose, cx);
                } else if self.active_screen.is_some() {
                    self.close_screen(cx);
                    self.focus.focus(cx);
                    cx.invalidate();
                } else if crate::activity_watch::active_view_target().is_some() {
                    crate::activity_watch::close_viewer();
                    self.focus.focus(cx);
                    cx.invalidate();
                } else if self.presentation.pinned.is_some() {
                    return self.window_action("app.close_window", cx);
                } else if crate::alternate::profile().is_some() {
                    if !self.presentation.ghost
                        && let Some(outcome) = self.close_workspace_selection(self.terminals_shown.get() && self.focus.is_focused(cx))
                    {
                        return Some(outcome);
                    }
                    return self.window_action("app.close_window", cx);
                } else if self.terminals_shown.get() && self.focus.is_focused(cx) && self.focused_block_key().is_some() {
                    return self.workspace_action("pane.close", None, None, None, None, cx);
                } else {
                    return self.window_action("app.close_window", cx);
                }
                Some(ProviderRun::done(Value::Null))
            }
            "app.close_window" => {
                if self.window_requests.close.as_ref().is_some_and(|tx| !tx.is_closed()) {
                    return Some(ProviderRun::refused("This window is already closing."));
                }
                let (tx, rx) = oneshot::channel();
                self.window_requests.close = Some(tx);
                self.exit_screen_for_navigation(cx);
                if !self.close_presentation(cx) {
                    cx.request_close();
                }
                Some(confirmation(rx))
            }
            "client.window.fullscreen.toggle" => {
                if self.window_requests.fullscreen.as_ref().is_some_and(|(_, tx)| !tx.is_closed()) {
                    return Some(ProviderRun::refused("The window is still changing size."));
                }
                let (tx, rx) = oneshot::channel();
                self.window_requests.fullscreen = Some((!cx.is_fullscreen(), tx));
                cx.toggle_fullscreen();
                cx.invalidate();
                Some(confirmation(rx))
            }
            "client.visibility.toggle" => {
                let id = self.id;
                Some(blocking(move || toggle_visibility(id)))
            }
            "app.diagnostics" if crate::alternate::profile().is_some() => Some(preferences::diagnostics(&self.active_host)),
            "app.diagnostics" => Some(blocking(|| {
                preferences("rex", Some("diagnostics".into()))?;
                Ok(Value::Null)
            })),
            "client.permissions" | "host.permissions" => {
                let key = self.active_host.clone();
                if !the_hub().state.lock().unwrap_or_else(|e| e.into_inner()).hosts.contains_key(&key) {
                    return Some(ProviderRun::refused("The selected host is no longer available."));
                }
                Some(blocking(move || {
                    preferences("rex", Some(format!("host:{key}:permissions")))?;
                    Ok(Value::Null)
                }))
            }
            "client.version.copy" | "client.debug.copy" => {
                let text = {
                    let state = the_hub().state.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(host) = state.hosts.get(&self.active_host) else { return Some(ProviderRun::refused("Choose a host first.")) };
                    diagnostics(host, id == "client.debug.copy")
                };
                Some(copy(text))
            }
            _ => None,
        }
    }
}

pub(super) fn copy(text: String) -> ProviderRun {
    copy_returning(text, Value::Null)
}

pub(super) fn copy_returning(text: String, result: Value) -> ProviderRun {
    let (tx, rx) = oneshot::channel();
    crate::hub::copy_terminal_text(text, move |accepted| {
        let _ = tx.send(accepted);
    });
    copy_reply(rx, result)
}

fn copy_reply(rx: oneshot::Receiver<bool>, result: Value) -> ProviderRun {
    let permit = automation::Permit::current().unwrap_or_default();
    ProviderRun::pending(async move {
        if let Ok(accepted) = rx.await {
            if accepted {
                return Ok(result);
            }
            // An explicit refusal means the previous clipboard survived.
            permit.waiting()?;
        }
        Err("The display did not accept the copy.".into())
    })
}

pub(super) fn server_number(host: &crate::hub::HostRuntime) -> Option<&str> {
    let version = host.server_version.as_ref().filter(|_| host.conn_state == HostConnState::Connected);
    version.map(|v| v.version.as_str()).filter(|v| v.len() <= 64 && v.bytes().any(|b| b.is_ascii_digit()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-_".contains(&b)))
}

// Hostnames, paths, server messages and terminal text stay off the clipboard.
pub(super) fn diagnostics(host: &crate::hub::HostRuntime, debug: bool) -> String {
    let connected = host.conn_state == HostConnState::Connected;
    let version = host.server_version.as_ref().filter(|_| connected);
    let number = server_number(host).unwrap_or_else(|| if connected { olo_kit::words::tr("unknown") } else { olo_kit::words::tr_keyed("Disconnected", "disconnected") });
    let mut text = format!("Olo Rex Client {}", env!("CARGO_PKG_VERSION"));
    let mut line = |label: String| {
        text.push('\n');
        text.push_str(&label);
    };
    line(olo_kit::tr!("Rex server {}", number));
    if let Some(version) = version {
        line(olo_kit::tr!("Server API maximum {}", version.api_revision));
    }
    if host.api_revision() != 0 {
        line(olo_kit::tr!("Selected API {}", host.api_revision()));
    }
    if debug {
        if crate::alternate::profile().is_some() {
            // The build target is enough. Never read the machine's name or system files.
            line(format!("{} · {} ({})", olo_kit::words::tr("Platform"), std::env::consts::OS, std::env::consts::ARCH));
        }
        let tabs: usize = host.sessions.values().map(|s| s.windows.len()).sum();
        let panes: usize = host.sessions.values().flat_map(|s| &s.windows).map(|w| w.all_blocks().count()).sum();
        line(olo_kit::tr!("{} sessions, {} tabs, {} panes", host.sessions.len(), tabs, panes));
        line(olo_kit::tr!("{} keyboard diagnostics", host.keymap_diagnostics.len()));
    }
    if crate::alternate::profile().is_some() && connected {
        host.describe_streams(&mut text, debug);
    }
    text
}

pub(super) fn blocking(perform: impl FnOnce() -> Result<Value, String> + Send + 'static) -> ProviderRun {
    ProviderRun::waiting(|permit| async move {
        tokio::task::spawn_blocking(move || {
            permit.begin()?;
            perform()
        })
        .await
        .map_err(|e| e.to_string())?
    })
}

pub(super) fn preferences(panel: &str, tab: Option<String>) -> Result<(), String> {
    let program = olo_xdg::find_program("olo-preferences").ok_or("Couldn’t find Preferences.")?;
    let mut argv = vec![program.into_os_string(), panel.into()];
    if let Some(tab) = tab {
        argv.extend(["--tab".into(), tab.into()]);
    }
    olo_xdg::open::spawn(&argv).map_err(|e| e.to_string())
}

// Opening a panel from a command need not follow a key or click.
// Only the requested surface should take focus, even with several workspaces.
pub(super) fn raise_panel<V: View>(window: &WindowHandle<V>) {
    let target = window.clone();
    window.with(move |cx| {
        let Some(surface) = cx.surface_id() else {
            cx.activate_window();
            return;
        };
        let worker = std::thread::Builder::new().name("rex-raise-panel".into()).spawn(move || {
            if let Ok(mut client) = olo_protocol::Client::connect_until(Instant::now() + Duration::from_secs(2))
                && let Ok(Reply::Windows { windows }) = client.request(&Request::ListWindows)
                && let Some(id) = panel_id(&windows, olo_kit::app_id(), surface)
                && target.is_open()
                && matches!(client.request(&Request::Activate { id }), Ok(Reply::Ok))
            {
                return;
            }
            target.with(|cx| cx.activate_window());
        });
        if worker.is_err() {
            cx.activate_window();
        }
    });
}

fn panel_id(windows: &[olo_protocol::WindowInfo], app: &str, surface: u32) -> Option<olo_protocol::WindowId> {
    let pid = Some(std::process::id() as i32);
    let mut found = windows.iter().filter(|w| w.pid == pid && w.app_id == app && w.surface == Some(surface));
    let id = found.next()?.id;
    (surface != 0 && !app.is_empty() && found.next().is_none()).then_some(id)
}

fn toggle_visibility(id: WinId) -> Result<Value, String> {
    let mut client = olo_protocol::Client::connect_until(Instant::now() + Duration::from_secs(3)).map_err(|e| e.to_string())?;
    let Reply::Windows { windows } = client.request(&Request::ListWindows).map_err(|e| e.to_string())? else {
        return Err("Couldn’t identify the Rex windows.".into());
    };
    let pid = Some(std::process::id() as i32);
    let app = olo_kit::app_id();
    let (ids, hide) = {
        let registry = wins();
        let surface = registry.map.get(&id).and_then(|slot| slot.selection.surface).ok_or("The workspace closed.")?;
        let ours: HashSet<_> = registry.map.values().filter(|slot| slot.role == WinRole::Workspace).filter_map(|slot| slot.selection.surface).collect();
        let group: Vec<_> = windows.iter().filter(|w| w.pid == pid && w.app_id == app && w.surface.is_some_and(|s| ours.contains(&s))).collect();
        if !group.iter().any(|w| w.surface == Some(surface)) {
            return Err("The workspace changed.".into());
        }
        let hide = group.iter().any(|w| w.focused);
        (group.iter().filter(|w| !hide || !w.minimized).map(|w| w.id).collect::<Vec<_>>(), hide)
    };
    let mut request = |r: Request| match client.request(&r) {
        Ok(Reply::Ok) => Ok(()),
        Err(error) => Err(error.to_string()),
        _ => Err("The desktop did not confirm the change.".into()),
    };
    if hide {
        for id in ids {
            request(Request::Minimize { id })?;
        }
    } else {
        request(Request::ActivateAll { ids })?;
    }
    Ok(json!({"shown":!hide}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::HostRuntime;
    use olo_rex_client::ServerVersion;

    #[test]
    fn a_panel_raises_only_its_own_unambiguous_surface() {
        let pid = std::process::id() as i32;
        let window = |id: u64, pid: i32, app: &str, surface: u32| -> olo_protocol::WindowInfo {
            serde_json::from_value(json!({
                "id": id, "surface": surface, "pid": pid, "app_id": app, "title": "Preferences",
                "workspace": 0, "minimized": false, "focused": false,
            }))
            .unwrap()
        };
        let mut windows = vec![window(1, pid, "client", 10), window(2, pid ^ 1, "client", 11), window(3, pid, "other", 11)];
        assert_eq!(panel_id(&windows, "client", 11), None);
        windows.push(window(4, pid, "client", 11));
        assert_eq!(panel_id(&windows, "client", 11), Some(4));
        windows.push(window(5, pid, "client", 11));
        assert_eq!(panel_id(&windows, "client", 11), None);
    }

    #[tokio::test]
    async fn copy_pane_id_returns_the_id_only_after_the_display_accepts_it() {
        for answer in [Some(true), Some(false), None] {
            let (send, receive) = oneshot::channel();
            let mut pending = Box::pin(copy_reply(receive, json!("pane-17")).finish());
            tokio::select! {
                biased;
                _ = &mut pending => panic!("the command finished before the display replied"),
                _ = tokio::task::yield_now() => {}
            }
            if let Some(accepted) = answer {
                send.send(accepted).unwrap();
            } else {
                drop(send);
            }
            match pending.await {
                Ok(id) => {
                    assert_eq!(answer, Some(true));
                    assert_eq!(id, "pane-17");
                }
                Err(error) => {
                    assert_ne!(answer, Some(true));
                    assert_eq!(error.message, "The display did not accept the copy.");
                }
            }
        }
    }

    #[test]
    fn copied_diagnostics_omit_addresses_paths_and_terminal_text() {
        let mut host = HostRuntime::test_connected("private.example", HashMap::new());
        host.label = "alice".into();
        host.endpoint_raw = "ssh://alice@private.example".into();
        host.server_version = Some(ServerVersion { version: "0.9.3".into(), api_revision: 75, commit: "private commit".into(), ..Default::default() });
        let text = diagnostics(&host, true);
        assert!(text.contains(env!("CARGO_PKG_VERSION")));
        assert!(text.contains("0.9.3") && text.contains("75"));
        assert!(!text.contains("private") && !text.contains("alice"));
        host.server_version.as_mut().unwrap().version = "3\nprivate info".repeat(512);
        let text = diagnostics(&host, true);
        assert!(!text.contains("private"));
        assert!(text.len() < 512);
    }

    #[test]
    fn local_diagnostics_report_the_selected_api_and_a_refused_copy_preserves_the_previous_text() {
        use olo_kit::{clipboard, lint::drawn};

        let Some(desk) = client_tests::Desk::open("ui::windows::tests::local_diagnostics_report_the_selected_api_and_a_refused_copy_preserves_the_previous_text") else { return };
        let selected = {
            let mut state = desk.hub.state.lock().unwrap();
            let host = state.hosts.get_mut("local").unwrap();
            host.label = "private label".into();
            host.server_version = Some(ServerVersion { version: "0.9.3".into(), api_revision: 75, commit: "private commit".into(), ..Default::default() });
            host.api_revision()
        };
        assert!((1..75).contains(&selected));
        let run = |id: &'static str| {
            let command = drawn(&desk.window, move |cx| cx.update_main_view(|view: &mut RexWindow, cx| view.run_command(id, None, cx)).unwrap());
            desk.hub.rt.block_on(async { tokio::time::timeout(Duration::from_secs(5), command.finish()).await.unwrap().map_err(|error| error.message) })
        };
        let copied = || {
            let (tx, rx) = std::sync::mpsc::channel();
            clipboard::paste_item(move |item| tx.send(item.and_then(|i| i.text())).unwrap());
            rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap()
        };

        let version = format!("Olo Rex Client {}\nRex server 0.9.3\nServer API maximum 75\nSelected API {selected}", env!("CARGO_PKG_VERSION"));
        let debug = format!("{version}\n0 sessions, 0 tabs, 0 panes\n0 keyboard diagnostics");
        for (id, expected, refused) in [("client.version.copy", version, "client.debug.copy"), ("client.debug.copy", debug, "client.version.copy")] {
            assert_eq!(run(id).unwrap(), Value::Null);
            assert_eq!(copied(), expected);
            clipboard::headless_refuse(true);
            let result = run(refused);
            clipboard::headless_refuse(false);
            assert_eq!(result.unwrap_err(), "The display did not accept the copy.");
            assert_eq!(copied(), expected);
        }
    }

    #[tokio::test]
    async fn a_declined_fullscreen_request_expires_before_the_next_toggle() {
        let mut state = WindowRequests::default();
        let (send, receive) = oneshot::channel();
        state.fullscreen = Some((true, send));
        // A compositor can keep returning the original state.
        state.observed(false);
        let failure = wait_for_window(receive, Duration::ZERO).finish().await.unwrap_err();
        assert_eq!(failure.message, "The window did not confirm the change.");
        assert!(state.fullscreen.as_ref().unwrap().1.is_closed());
        state.observed(false);
        assert!(state.fullscreen.is_none());

        let (send, receive) = oneshot::channel();
        state.fullscreen = Some((true, send));
        state.observed(true);
        assert_eq!(confirmation(receive).finish().await.map_err(|e| e.message), Ok(json!({"fullscreen":true})));
    }

    #[test]
    fn a_window_request_does_not_finish_on_the_old_state() {
        let mut state = WindowRequests::default();
        let (send, mut result) = oneshot::channel();
        state.fullscreen = Some((true, send));
        state.observed(false);
        assert!(matches!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        state.observed(true);
        assert_eq!(result.try_recv().unwrap(), json!({"fullscreen":true}));
        assert!(state.fullscreen.is_none());
    }

    #[test]
    fn contextual_close_asks_about_the_selected_tab_when_the_sidebar_has_focus() {
        use crate::ui::client_tests::{Desk, select_copy_test_pane};
        use olo_kit::lint::drawn;
        let Some(desk) = Desk::open_otalk("ui::windows::tests::contextual_close_asks_about_the_selected_tab_when_the_sidebar_has_focus") else { return };
        let original = select_copy_test_pane(&desk);
        drawn(&desk.window, |cx| {
            cx.update_main_view(|v: &mut RexWindow, cx| {
                assert!(matches!(v.run_command("client.sidebar.filter.focus", None, cx), ProviderRun::Ready(Ok(_))));
            })
            .unwrap();
        });
        let close = drawn(&desk.window, |cx| {
            cx.update_main_view(|v: &mut RexWindow, cx| {
                assert!(!v.focus.is_focused(cx));
                assert_eq!(v.focused_block_key().unwrap().block_id, "B");
                v.run_command("client.close", None, cx)
            })
            .unwrap()
        });
        let wait = Duration::from_secs(3);
        let end = Instant::now() + wait;
        loop {
            let canceled = olo_kit::ask_windows(wait, |cx| {
                if cx.window_title().as_ref() != olo_kit::words::tr("Close Tab") {
                    return None;
                }
                cx.request_close();
                Some(())
            });
            if !canceled.is_empty() {
                assert_eq!(canceled.len(), 1);
                break;
            }
            assert!(desk.window.is_open() && Instant::now() < end, "Expected Close Tab in the original workspace");
            std::thread::yield_now();
        }
        let error = desk.hub.rt.block_on(async { tokio::time::timeout(wait, close.finish()).await.unwrap().unwrap_err() });
        assert_eq!(error.message, "The action was canceled.");
        assert!(desk.window.is_open());
        let selected = drawn(&desk.window, |cx| cx.update_main_view(|v: &mut RexWindow, _| v.focused_block_key().unwrap()).unwrap());
        assert!(Arc::ptr_eq(&desk.hub.state.lock().unwrap().blocks[&selected], &original));
    }
}
