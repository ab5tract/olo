//! Terminal commands from shortcuts, menus and the workspace action catalog.
use super::*;
use olo_rex_term::copy_mode::CopyCommand;

/// The terminal that had keyboard focus in this window. Replacing a
/// snapshot changes the frame owner even if the block ID stayed the same.
#[derive(Clone)]
pub(super) struct TerminalFocus {
    pub(super) key: BlockKey,
    pub(super) owner: u64,
    pub(super) control: olo_rex_client::ControlClient,
}

impl TerminalFocus {
    fn change(hub: &Arc<RexHub>, previous: &mut Option<Self>, next: Option<Self>) -> Option<BlockKey> {
        if let (Some(old), Some(new)) = (previous.as_ref(), next.as_ref())
            && old.owner == new.owner
            && old.key == new.key
            && old.control.same_connection(&new.control)
        {
            return None;
        }
        let old = std::mem::replace(previous, next);
        if let Some(target) = &old {
            target.report(hub, false);
        }
        if let Some(target) = previous {
            target.report(hub, true);
        }
        old.map(|target| target.key)
    }

    fn requested(&self, hub: &RexHub, blur: bool) -> bool {
        let state = hub.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(block) = state.blocks.get(&self.key) else { return false };
        let mut block = block.lock().unwrap_or_else(|e| e.into_inner());
        if block.frame.owner != self.owner {
            return false;
        }
        if blur {
            block.mouse_held = None;
        }
        block.input_ready && block.terminal.focus_reporting_mode() && state.hosts.get(&self.key.host_key).and_then(|host| host.control.as_ref()).is_some_and(|live| live.same_connection(&self.control))
    }

    fn report(&self, hub: &Arc<RexHub>, focused: bool) {
        if !self.requested(hub, !focused) || !self.control.supports("block.event") {
            return;
        }
        let target = self.clone();
        let weak = Arc::downgrade(hub);
        hub.queue_terminal_action(&self.key, &self.control, false, async move {
            let Some(hub) = weak.upgrade() else { return };
            if target.requested(&hub, false) {
                let key = &target.key;
                let _ = target.control.block_event(&key.session_id, &key.block_id, olo_rex_client::BlockEvent::Focus { focused }).await;
            }
        });
    }
}

impl RexWindow {
    pub(super) fn update_terminal_focus(&mut self, next: Option<TerminalFocus>, cx: &mut olo_kit::Cx<Self>) {
        if let Some(hub) = HUB.get()
            && let Some(key) = TerminalFocus::change(hub, &mut self.terminal_focus, next)
            && let Some(visual) = cx.window_state::<PaneVisuals>().0.get(&key)
        {
            visual.drag_anchor.set(None);
            visual.reported_point.set(None);
        }
    }

    /// Capture the destination before asking the clipboard, including the
    /// program and paste mode that were active when the request arrived.
    pub(super) fn paste_clipboard(&mut self, cx: &mut olo_kit::Cx<Self>) -> ProviderRun {
        let Some(key) = self.focused_block_key() else { return ProviderRun::refused("Select a terminal first.") };
        let hub = the_hub();
        let Some(control) = hub.state.lock().unwrap_or_else(|e| e.into_inner()).hosts.get(&key.host_key).and_then(|h| h.control.clone()) else {
            return ProviderRun::refused("The Rex server disconnected.");
        };
        let Some((block, local)) = self.paste_target(&key, &control) else { return ProviderRun::refused("Select a terminal first.") };
        let pane = hub.file_pane(&key).and_then(|pane| pane.for_command(false));
        let (terminal, mode) = {
            let g = block.lock().unwrap_or_else(|e| e.into_inner());
            (g.is_terminal, PasteMode::read(&g))
        };
        if mode.is_none() && (terminal || !pane.as_ref().is_ok_and(|p| p.can_send_files())) {
            return ProviderRun::refused("The pane is not ready for a paste.");
        }
        let (pending, result) = match automation::Permit::current() {
            Some(permit) => {
                if let Err(why) = permit.waiting() {
                    return ProviderRun::refused(why);
                }
                let (pending, result) = WaitingPaste::new(permit);
                (Some(pending), result)
            }
            None => (None, ProviderRun::done(Value::Null)),
        };
        let target = PasteTarget { key, control, block: Arc::downgrade(&block), mode, pending };
        let send = cx.messenger();
        let image = send.clone();
        let send_text = move |target: PasteTarget, text: String| {
            if local {
                send.send(WinMsg::PasteText(target, text));
            } else {
                the_hub().rt.spawn_blocking(move || {
                    let home = crate::hub::local_home().map(PathBuf::from);
                    let rewritten = rewrite_local_paths_for_remote(&text, home.as_deref(), |path| path.exists());
                    send.send(WinMsg::PasteText(target, rewritten));
                });
            }
        };
        olo_kit::clipboard::paste_item(move |item| {
            if let Some(text) = item.and_then(|i| i.text()).filter(|s| !s.is_empty()) {
                send_text(target, text);
                return;
            }
            olo_kit::clipboard::paste_as(vec!["x-special/gnome-copied-files".into(), "text/uri-list".into(), "image/png".into(), "image/".into()], move |got| {
                if let Some((mime, bytes)) = got {
                    if let Some((paths, _)) = olo_kit_base::clipboard::copied_files(&mime, &bytes) {
                        let joined = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
                        if !joined.is_empty() {
                            send_text(target, joined);
                            return;
                        }
                    }
                    if mime.starts_with("image/") {
                        match pane {
                            Ok(pane) => {
                                image.send(WinMsg::PasteImage(target, pane, mime, bytes));
                            }
                            Err(reason) => target.refuse(reason),
                        }
                        return;
                    }
                }
                target.refuse("The clipboard has no text, file paths or picture.");
            });
        });
        result
    }

    pub(super) fn paste_image(&mut self, target: PasteTarget, pane: crate::hub::files::Pane, mime: String, bytes: Vec<u8>) {
        if !target.current(self) || pane.check().is_err() {
            target.refuse("The terminal changed before the picture arrived.");
            return;
        }
        if let Some(pending) = target.pending {
            pending.complete(ProviderRun::pending(async move {
                pane.permit.waiting()?;
                let path = tokio::task::spawn_blocking(move || pasted_image_file(&mime, &bytes)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
                pane.permit.waiting()?;
                pane.check()?;
                pane.insert_files(vec![path]).await?;
                Ok(Value::Null)
            }));
        } else {
            let feedback = Feedback::start(self.id);
            the_hub().rt.spawn_blocking(move || match pasted_image_file(&mime, &bytes) {
                Ok(path) => pane.upload_files(vec![path], feedback),
                Err(e) => feedback.problem("Couldn’t paste the picture.", e),
            });
        }
    }

    pub(super) fn review_paste(&mut self, target: PasteTarget, text: String, cx: &mut olo_kit::Cx<Self>) {
        if !target.current(self) {
            target.refuse("The terminal changed before the clipboard replied.");
            return;
        }
        let Some(mode) = &target.mode else { return target.refuse("Select a terminal to paste text.") };
        if !needs_confirmation(&text, mode.bracketed) {
            target.write(self.id, &text);
            return;
        }

        let automated = target.pending.clone();
        let pending = std::cell::Cell::new(Some(text));
        let answer = cx.listener(move |view: &mut Self, choice: &Option<usize>, _| {
            let Some(text) = pending.take() else { return };
            if *choice != Some(0) {
                target.refuse("Paste cancelled.");
                return;
            }
            if target.current(view) {
                target.write(view.id, &text);
            } else if target.pending.is_some() {
                target.refuse("The terminal or its input mode changed.");
            } else {
                Feedback::start(view.id).problem("Rex didn’t paste the text.", "The terminal or its input mode changed. Check the pane and paste again.");
            }
        });
        let message = "Paste into this terminal?\n\nThe text contains line breaks or control characters. Pasting it could run commands immediately.";
        let prompt = olo_kit::widgets::open_alert(cx, "Paste Text", "warning", message, &["Paste", "Cancel"], answer);
        if let Some(pending) = automated {
            let result = prompt.ok_or_else(|| "Couldn’t open the paste confirmation.".to_owned()).and_then(|window| pending.permit.prompt(&window.handle(cx)));
            if let Err(why) = result {
                pending.complete(ProviderRun::refused(why));
            }
        }
    }

    fn paste_target(&mut self, key: &BlockKey, control: &olo_rex_client::ControlClient) -> Option<(Arc<Mutex<crate::hub::BlockRuntime>>, bool)> {
        if self.active_screen.is_some() || self.overlay.is_some() || self.find_open || crate::activity_watch::active_view_target().is_some() || self.focused_block_key().as_ref() != Some(key) {
            return None;
        }
        let state = the_hub().state.lock().unwrap_or_else(|e| e.into_inner());
        let host = state.hosts.get(&key.host_key)?;
        host.control.as_ref().filter(|c| c.same_connection(control))?;
        Some((state.blocks.get(key)?.clone(), host.is_local))
    }

    pub(super) fn terminal_action(&mut self, command: &keymap::Command, cx: &mut olo_kit::Cx<Self>) -> Option<ProviderRun> {
        let provider = command.provider;
        match provider {
            "terminal.paste" => return Some(self.paste_clipboard(cx)),
            "terminal.copy"
            | "terminal.select_all"
            | "terminal.select_output"
            | "terminal.find"
            | "terminal.find_next"
            | "terminal.find_previous"
            | "terminal.scroll_page_up"
            | "terminal.scroll_page_down"
            | "terminal.scroll_top"
            | "terminal.scroll_bottom"
            | "terminal.prompt_prev"
            | "terminal.prompt_next" => {
                self.local_action(provider, cx);
                return Some(ProviderRun::done(Value::Null));
            }
            "client.scroll.lines" | "client.scroll.pages" | "terminal.copy_mode" | "terminal.clear_scrollback" | "terminal.reset" | "pane.send_key" => {}
            _ if command.id.starts_with("pane.copy_mode.") => {}
            _ => return None,
        }
        let Some(key) = self.focused_block_key() else { return Some(ProviderRun::refused("Select a terminal first.")) };
        let hub = the_hub();
        let (block, connection) = {
            let st = hub.state.lock().unwrap_or_else(|e| e.into_inner());
            (st.blocks.get(&key).cloned(), st.hosts.get(&key.host_key).and_then(|h| h.control.clone()))
        };
        let Some(block) = block else { return Some(ProviderRun::refused("The terminal closed.")) };
        let mut g = block.lock().unwrap_or_else(|e| e.into_inner());
        if !g.is_terminal {
            return Some(ProviderRun::refused("Select a terminal first."));
        }
        let args = command.args.as_ref().unwrap_or(&Value::Null);
        let result = match provider {
            "terminal.clear_scrollback" | "terminal.reset" | "pane.send_key" => {
                let owner = g.frame.owner;
                drop(g);
                let Some(ctrl) = connection else { return Some(ProviderRun::refused("The Rex server disconnected.")) };
                let command = if provider == "pane.send_key" {
                    let Some(name) = args["key"].as_str() else { return Some(ProviderRun::refused("Missing key.")) };
                    match keymap::parse_send_key(name) {
                        Ok(key) => OrderedCommand::Key(key),
                        Err(e) => return Some(ProviderRun::refused(e)),
                    }
                } else if provider == "terminal.reset" {
                    OrderedCommand::Reset
                } else {
                    OrderedCommand::Clear
                };
                return Some(command.queue(hub, key, ctrl, owner, automation::Permit::current()));
            }
            "client.scroll.lines" | "client.scroll.pages" => {
                let scrolled = if provider == "client.scroll.lines" {
                    let Some(n) = args["count"].as_i64().and_then(|n| isize::try_from(n).ok()) else { return Some(ProviderRun::refused("Enter a line count.")) };
                    g.terminal.scroll_delta(n)
                } else {
                    let Some(n) = args["count"].as_f64() else { return Some(ProviderRun::refused("Enter a page count.")) };
                    g.terminal.scroll_pages(n)
                };
                match scrolled {
                    Ok(()) => ProviderRun::done(Value::Null),
                    Err(e) => ProviderRun::failed(e.to_string()),
                }
            }
            _ => {
                let action = if provider == "terminal.copy_mode" {
                    if g.copy_mode.is_some() { CopyCommand::Exit } else { CopyCommand::Enter }
                } else {
                    match command.copy_command() {
                        Ok(action) => action,
                        Err(e) => return Some(ProviderRun::refused(e)),
                    }
                };
                if crate::alternate::profile().is_some()
                    && let Some(cm) = g.copy_mode.as_ref()
                    && let Some(run) = self.defer_copy(&key, &block, &g, cm, copy_history::Input::Action(action), cx)
                {
                    drop(g);
                    self.focus.focus(cx);
                    self.redraw_panes(cx);
                    return Some(run);
                }
                let result = apply_copy(&mut g, action);
                drop(g);
                match result {
                    Ok(CopyModeAction::Yank(text)) => {
                        copy_to_clipboard(self.id, text);
                    }
                    Ok(CopyModeAction::Continue | CopyModeAction::Exit) => {}
                    Err(reason) => return Some(ProviderRun::refused(reason)),
                }
                self.focus.focus(cx);
                self.redraw_panes(cx);
                return Some(ProviderRun::done(Value::Null));
            }
        };
        drop(g);
        self.redraw_panes(cx);
        Some(result)
    }
}

enum OrderedCommand {
    Key(olo_rex_client::KeyEvent),
    Paste(PasteMode, String),
    Clear,
    Reset,
}

impl OrderedCommand {
    fn queue(self, hub: &Arc<RexHub>, key: BlockKey, control: olo_rex_client::ControlClient, owner: u64, permit: Option<automation::Permit>) -> ProviderRun {
        if let Some(permit) = &permit
            && let Err(why) = permit.waiting()
        {
            return ProviderRun::refused(why);
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let typed = matches!(self, Self::Key(_) | Self::Paste(..));
        let target = key.clone();
        let ctrl = control.clone();
        let weak = Arc::downgrade(hub);
        // A physical key counts as typed immediately. An automated key
        // counts only once the request reaches the front of the queue.
        let queued = hub.queue_terminal_action(&key, &control, typed && permit.is_none(), async move {
            let Some(hub) = weak.upgrade() else { return };
            if tx.is_closed() {
                return;
            }
            let current = {
                let st = hub.state.lock().unwrap_or_else(|e| e.into_inner());
                st.hosts.get(&target.host_key).and_then(|h| h.control.as_ref()).is_some_and(|live| live.same_connection(&ctrl))
                    && st.blocks.get(&target).is_some_and(|block| {
                        let g = block.lock().unwrap_or_else(|e| e.into_inner());
                        g.input_ready && g.frame.owner == owner && !matches!(&self, Self::Paste(mode, _) if PasteMode::read(&g).as_ref() != Some(mode))
                    })
            };
            if !current {
                let _ = tx.send(Err("The terminal changed before the command ran.".to_owned()));
                return;
            }
            if let Some(permit) = permit {
                if let Err(why) = permit.begin() {
                    let _ = tx.send(Err(why));
                    return;
                }
                if typed {
                    hub.typed(&target);
                }
            }
            let (sid, bid) = (&target.session_id, &target.block_id);
            let paste_bytes = match &self {
                Self::Paste(_, text) => Some(text.len() as u64),
                _ => None,
            };
            let result = match self {
                Self::Key(key) => ctrl.block_event(sid, bid, olo_rex_client::BlockEvent::Key(key)).await,
                Self::Paste(_, text) => ctrl.terminal_write(sid, bid, &text).await,
                Self::Reset => ctrl.terminal_reset(sid, bid).await,
                Self::Clear => ctrl.terminal_clear(sid, bid).await,
            };
            let _ = tx.send(result.map_err(|e| e.to_string()).and_then(|answer| {
                if let Some(expected) = paste_bytes {
                    if answer.payload["bytes_written"].as_u64() != Some(expected) {
                        return Err("The server didn’t confirm the entire paste. Check the terminal before trying again.".into());
                    }
                    return Ok(Value::Null);
                }
                Ok(answer.payload)
            }));
        });
        if !queued {
            return ProviderRun::refused("The terminal is not ready for input.");
        }
        ProviderRun::pending(async move { rx.await.map_err(|_| "The Rex server disconnected before confirming the command.")? })
    }
}

/// The provider stays pending through the clipboard reply, any confirmation
/// dialog, and the final queued write or image transfer.
#[derive(Clone)]
struct WaitingPaste {
    permit: automation::Permit,
    next: Arc<Mutex<Option<tokio::sync::oneshot::Sender<ProviderRun>>>>,
}

impl WaitingPaste {
    fn new(permit: automation::Permit) -> (Self, ProviderRun) {
        let (tx, rx) = tokio::sync::oneshot::channel::<ProviderRun>();
        let result = ProviderRun::pending(async move {
            let operation = rx.await.map_err(|_| "The window closed before the paste could finish.")?;
            operation.finish().await.map_err(|error| error.message)
        });
        (Self { permit, next: Arc::new(Mutex::new(Some(tx))) }, result)
    }

    fn complete(&self, run: ProviderRun) {
        if let Some(reply) = self.next.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = reply.send(run);
        }
    }
}

#[derive(Clone)]
pub(crate) struct PasteTarget {
    key: BlockKey,
    control: olo_rex_client::ControlClient,
    block: std::sync::Weak<Mutex<crate::hub::BlockRuntime>>,
    /// A non-terminal block can accept a picture as a file.
    mode: Option<PasteMode>,
    pending: Option<WaitingPaste>,
}

impl PasteTarget {
    fn refuse(&self, reason: impl Into<String>) {
        if let Some(pending) = &self.pending {
            pending.complete(ProviderRun::refused(reason));
        }
    }

    fn current(&self, view: &mut RexWindow) -> bool {
        if self.pending.as_ref().is_some_and(|p| p.permit.waiting().is_err()) {
            return false;
        }
        let Some((block, _)) = view.paste_target(&self.key, &self.control) else { return false };
        std::sync::Weak::ptr_eq(&self.block, &Arc::downgrade(&block)) && PasteMode::unchanged(self.mode.as_ref(), &block.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn write(&self, id: WinId, text: &str) {
        let Some(mode) = &self.mode else { return self.refuse("Select a terminal to paste text.") };
        match encode_paste(text, mode.bracketed) {
            Ok(bytes) => {
                if let Some(pending) = &self.pending {
                    let Ok(text) = String::from_utf8(bytes) else { return self.refuse("The clipboard text isn’t valid UTF-8.") };
                    let command = OrderedCommand::Paste(mode.clone(), text);
                    pending.complete(command.queue(the_hub(), self.key.clone(), self.control.clone(), mode.owner, Some(pending.permit.clone())));
                } else {
                    the_hub().write_input(&self.key, bytes, Some(&self.control));
                }
            }
            Err(error) if self.pending.is_some() => self.refuse(error.to_string()),
            Err(error) => Feedback::start(id).problem("Rex couldn’t paste the text.", error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PasteMode {
    owner: u64,
    bracketed: bool,
    password: bool,
    process: Option<(u32, String)>,
}

impl PasteMode {
    fn unchanged(mode: Option<&Self>, block: &crate::hub::BlockRuntime) -> bool {
        match mode {
            Some(expected) => Self::read(block).as_ref() == Some(expected),
            None => !block.is_terminal,
        }
    }

    fn read(block: &crate::hub::BlockRuntime) -> Option<Self> {
        if !block.is_terminal || !block.input_ready || block.has_ended() || block.copy_mode.is_some() {
            return None;
        }
        Some(Self {
            owner: block.frame.owner,
            bracketed: block.terminal.bracketed_paste_mode(),
            password: block.password_prompt,
            process: block.process.as_ref().and_then(|p| p.foreground.as_ref().or(p.child.as_ref())).map(|p| (p.pid, p.name.clone())),
        })
    }
}

fn needs_confirmation(text: &str, bracketed: bool) -> bool {
    // Ghostty treats line endings as text inside a bracketed paste. A control
    // character can still end that paste or change what the terminal reads.
    (!bracketed && !paste_is_safe(text)) || text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

pub(super) fn apply_copy(g: &mut crate::hub::BlockRuntime, action: CopyCommand) -> Result<CopyModeAction, &'static str> {
    if action == CopyCommand::Enter {
        if g.copy_mode.is_none() {
            let (col, row) = g.render_state.cursor().viewport_pos.unwrap_or((0, 0));
            g.copy_mode = Some(CopyMode::enter(&g.terminal, col, row));
        }
        return Ok(CopyModeAction::Continue);
    }
    let Some(mut cm) = g.copy_mode.take() else {
        return if action == CopyCommand::Exit { Ok(CopyModeAction::Exit) } else { Err("Enter Copy Mode first.") };
    };
    let result = cm.apply(&mut g.terminal, action);
    if result == CopyModeAction::Continue {
        g.copy_mode = Some(cm);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_reports_follow_the_keyboard_once_in_order_and_skip_replaced_screens() {
        let hub = RexHub::test_offline(|_| {});
        let (control, mut requests) = hub.rt.block_on(hub.test_requests_at(Some(31)));
        hub.state.lock().unwrap().hosts.insert("local".into(), crate::hub::HostRuntime::test_connected("local", HashMap::new()));
        hub.test_action_queue(&control);
        let pane = |id: &str, reports: bool| {
            let key = BlockKey { host_key: "local".into(), session_id: "shell".into(), block_id: id.into() };
            let mut block = crate::hub::BlockRuntime::new(32, 6, &TerminalTheme::default());
            block.data_connected = true;
            block.input_ready = true;
            if reports {
                block.terminal.vt_write(b"\x1b[?1004h");
            }
            let owner = block.frame.owner;
            hub.state.lock().unwrap().blocks.insert(key.clone(), Arc::new(Mutex::new(block)));
            TerminalFocus { key, owner, control: control.clone() }
        };
        let a = pane("a", true);
        let b = pane("b", true);
        let silent = pane("silent", false);
        let mut last = None;
        let mut focus = |next| TerminalFocus::change(&hub, &mut last, next);
        assert_eq!(focus(Some(a.clone())), None);
        assert_eq!(focus(Some(a.clone())), None);
        let first = hub.state.lock().unwrap().blocks[&a.key].clone();
        first.lock().unwrap().mouse_held = Some(VtButton::Left);
        assert_eq!(focus(Some(b.clone())), Some(a.key.clone()));
        assert_eq!(first.lock().unwrap().mouse_held, None);
        assert_eq!(focus(None), Some(b.key));
        assert_eq!(focus(None), None);
        focus(Some(silent));
        let stale = pane("stale", true);
        focus(Some(stale));
        let _replacement = pane("stale", true);
        focus(None);
        let (done, finished) = tokio::sync::oneshot::channel();
        assert!(hub.queue_otalk(&a.key, &control, async move {
            let _ = done.send(());
        }));
        hub.rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                for (id, action) in [("a", "in"), ("a", "out"), ("b", "in"), ("b", "out")] {
                    let (request, answer) = requests.recv().await.unwrap();
                    assert_eq!(request["method"], "block.event");
                    assert_eq!(request["payload"], json!({"session_id":"shell","block_id":id,"event":{"type":"focus","payload":{"action":action}}}));
                    answer.send(json!({})).unwrap();
                }
                tokio::select! {
                    result = finished => result.unwrap(),
                    extra = requests.recv() => panic!("unexpected focus report {:?}", extra.map(|(request, _)| request)),
                }
            })
            .await
            .unwrap();
        });
    }

    #[test]
    fn an_expired_terminal_command_never_reaches_the_ordered_stream() {
        let hub = RexHub::test_offline(|_| {});
        let (ctrl, mut requests) = hub.rt.block_on(hub.test_requests_at(Some(31)));
        let key = BlockKey { host_key: "local".into(), session_id: "test".into(), block_id: "shell".into() };
        let mut block = crate::hub::BlockRuntime::new(16, 4, &TerminalTheme::default());
        block.data_connected = true;
        block.input_ready = true;
        let owner = block.frame.owner;
        hub.state.lock().unwrap().hosts.insert("local".into(), crate::hub::HostRuntime::test_connected("local", HashMap::new()));
        hub.state.lock().unwrap().blocks.insert(key.clone(), Arc::new(Mutex::new(block)));
        hub.test_action_queue(&ctrl);
        for command in [OrderedCommand::Clear, OrderedCommand::Reset, OrderedCommand::Key(keymap::parse_send_key("enter").unwrap())] {
            let (permit, submission) = automation::Permit::test(Instant::now() + Duration::from_secs(10));
            let run = command.queue(&hub, key.clone(), ctrl.clone(), owner, Some(permit));
            assert!(matches!(run, ProviderRun::Pending(_)));
            drop(submission);
            hub.rt.block_on(async {
                let error = tokio::time::timeout(Duration::from_secs(2), run.finish()).await.unwrap().unwrap_err();
                assert!(error.message.contains("cancel") || error.message.contains("disconnect"), "{}", error.message);
            });
            assert!(requests.try_recv().is_err());
        }
    }

    #[test]
    fn an_automated_paste_waits_for_one_write_and_checks_the_mode_at_dispatch() {
        let hub = RexHub::test_offline(|_| {});
        let (control, mut requests) = hub.rt.block_on(hub.test_requests_at(Some(31)));
        let key = BlockKey { host_key: "local".into(), session_id: "test".into(), block_id: "paste".into() };
        let mut block = crate::hub::BlockRuntime::new(16, 4, &TerminalTheme::default());
        block.data_connected = true;
        block.input_ready = true;
        block.terminal.vt_write(b"\x1b[?2004h");
        let mode = PasteMode::read(&block).unwrap();
        let owner = block.frame.owner;
        let block = Arc::new(Mutex::new(block));
        hub.state.lock().unwrap().hosts.insert("local".into(), crate::hub::HostRuntime::test_connected("local", HashMap::new()));
        hub.state.lock().unwrap().blocks.insert(key.clone(), block.clone());
        hub.test_action_queue(&control);
        let paste = || {
            let (permit, submission) = automation::Permit::test(Instant::now() + Duration::from_secs(10));
            let (waiting, run) = WaitingPaste::new(permit.clone());
            let encoded = String::from_utf8(encode_paste("नमस्ते", mode.bracketed).unwrap()).unwrap();
            let command = OrderedCommand::Paste(mode.clone(), encoded);
            waiting.complete(command.queue(&hub, key.clone(), control.clone(), owner, Some(permit)));
            (run, submission)
        };
        let (run, _submission) = paste();
        hub.rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), async {
                let mut pending = Box::pin(run.finish());
                let (request, answer) = tokio::select! {
                    _ = &mut pending => panic!("paste completed before sending text"),
                    pair = requests.recv() => pair.unwrap(),
                };
                assert_eq!(request["method"], "com.superlogical.terminal.write");
                assert_eq!(request["payload"]["args"]["data"], "\x1b[200~नमस्ते\x1b[201~");
                let bytes = request["payload"]["args"]["data"].as_str().unwrap().len();
                answer.send(json!({"bytes_written":bytes})).unwrap();
                assert_eq!(pending.await.map_err(|e| e.message), Ok(Value::Null));
            })
            .await
            .unwrap();
        });
        let (run, _submission) = paste();
        block.lock().unwrap().terminal.vt_write(b"\x1b[?2004l");
        hub.rt.block_on(async {
            assert!(tokio::time::timeout(Duration::from_secs(2), run.finish()).await.unwrap().is_err());
        });
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn terminal_paste_confirms_line_breaks_only_when_they_can_submit_input() {
        for bracketed in [true, false] {
            assert!(!needs_confirmation("hello", bracketed));
            assert!(!needs_confirmation("one\ttwo", bracketed));
            assert!(needs_confirmation("one\x1b[201~two", bracketed));
            assert!(needs_confirmation("one\u{9b}201~two", bracketed));
            assert!(needs_confirmation("one\0two", bracketed));
            for text in ["one\ntwo", "one\r\ntwo", "one\rtwo", "one\n"] {
                assert_eq!(needs_confirmation(text, bracketed), !bracketed);
            }
        }
    }

    #[test]
    fn a_picture_only_pane_cannot_turn_into_a_terminal_mid_paste() {
        let mut block = crate::hub::BlockRuntime::new(24, 8, &TerminalTheme::default());
        block.is_terminal = false;
        assert!(PasteMode::unchanged(None, &block));
        assert_eq!(PasteMode::read(&block), None);
        block.is_terminal = true;
        assert!(!PasteMode::unchanged(None, &block));
        block.input_ready = true;
        assert!(!PasteMode::unchanged(None, &block));
    }

    #[test]
    fn a_confirmed_paste_has_to_stay_in_the_same_mode() {
        let mut block = crate::hub::BlockRuntime::new(24, 8, &TerminalTheme::default());
        assert!(PasteMode::read(&block).is_none());
        block.input_ready = true;
        let original = PasteMode::read(&block).unwrap();
        block.terminal.vt_write(b"\x1b[?2004h");
        assert_ne!(PasteMode::read(&block), Some(original));
        block.copy_mode = Some(CopyMode::enter(&block.terminal, 0, 0));
        assert!(PasteMode::read(&block).is_none());
    }

    #[test]
    fn named_copy_commands_preserve_the_cursor_and_yank_once() {
        let mut block = crate::hub::BlockRuntime::new(24, 8, &TerminalTheme::default());
        block.terminal.vt_write(b"hello world");
        let mut run = |name: &str, args: Option<Value>| {
            let command = keymap::decode_action(&format!("pane.copy_mode.{name}"), args).unwrap().copy_command().unwrap();
            apply_copy(&mut block, command)
        };
        assert!(run("move", Some(json!({"to":"left"}))).is_err());
        run("enter", None).unwrap();
        run("move", Some(json!({"to":"line_start"}))).unwrap();
        run("move", Some(json!({"to":"right","select":true,"count":4}))).unwrap();
        run("enter", None).unwrap();
        assert_eq!(run("yank", None), Ok(CopyModeAction::Yank("hello".into())));
        assert!(run("yank", None).is_err());
        assert_eq!(run("exit", None), Ok(CopyModeAction::Exit));
        assert!(block.copy_mode.is_none());
    }
}
