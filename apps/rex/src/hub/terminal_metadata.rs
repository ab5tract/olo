//! Terminal replies and events carry the control connection's sequence number.
//! A slow reply must not put an old title or input mode back on a pane.
use super::*;
use olo_rex_client::{BlobReadResponse, ProcessOwner, ProgramResumeRecord, RpcResult, TerminalModes, TerminalPwd, TerminalTitle};

#[derive(Default)]
pub(super) struct Metadata {
    title_seq: u64,
    title_owner: Option<ProcessOwner>,
    pwd_seq: u64,
    pwd_owner: Option<ProcessOwner>,
    folder_label: Option<String>,
    modes: Option<RpcResult<TerminalModes>>,
    input_seq: u64,
    process_generation: Option<u64>,
    progress_seq: u64,
    progress: Option<(String, Option<u8>)>,
    resume: Option<RpcResult<Vec<ProgramResumeRecord>>>,
}

#[derive(Default)]
pub(super) struct Snapshot {
    title: Option<RpcResult<TerminalTitle>>,
    pwd: Option<RpcResult<TerminalPwd>>,
    modes: Option<RpcResult<TerminalModes>>,
    resume: Option<RpcResult<Vec<ProgramResumeRecord>>>,
}

impl Snapshot {
    pub(super) async fn read(ctrl: &ControlClient, sid: &str, bid: &str, changed: Option<&str>, had_resume: bool) -> Self {
        if crate::alternate::profile().is_none() {
            return Self::default();
        }
        let wants = |name| changed.is_none_or(|event| event == name);
        // The resume list can include arguments and environment variables. Read it only
        // to repair a dropped event or refresh a list the host has already sent us.
        let resume = ctrl.api_revision() >= 24 && (changed == Some("program_resume_changed") || (changed.is_none() && had_resume));
        let (title, pwd, modes, resume) = tokio::join!(
            async { if wants("title_changed") { ctrl.terminal_title(sid, bid).await.ok() } else { None } },
            async { if wants("pwd_changed") { ctrl.terminal_pwd(sid, bid).await.ok() } else { None } },
            async { if wants("modes_changed") { ctrl.terminal_modes(sid, bid).await.ok() } else { None } },
            async { if resume { ctrl.terminal_program_resume_records(sid, bid).await.ok() } else { None } },
        );
        Self { title, pwd, modes, resume }
    }
}

pub(super) fn browser_folder(ctrl: &ControlClient, creator: &str) -> bool {
    creator == "com.superlogical.fs" && ctrl.api_revision() >= 61 && crate::alternate::profile().is_some() && ctrl.supports("session.describe_block") && ctrl.supports("block.method")
}

impl RexHubInner {
    /// A file browser may present a terminal grid while the shell's
    /// qualified pwd method still belongs only to the shell provider.
    pub(super) async fn refresh_browser_folder(&self, ctrl: &ControlClient, key: &BlockKey, pane: &Arc<Mutex<BlockRuntime>>) {
        // Hold the connection and pane together only while checking or
        // publishing. Either can change between the two server replies.
        let current = || {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let host = state.hosts.get(&key.host_key)?;
            if ctrl.is_closed() || !host.control.as_ref()?.same_connection(ctrl) || !Arc::ptr_eq(state.blocks.get(key)?, pane) {
                return None;
            }
            let block = pane.lock().unwrap_or_else(|e| e.into_inner());
            (block.is_terminal && browser_folder(ctrl, &block.creator_name)).then_some((state, block))
        };
        if current().is_none() {
            return;
        }
        let Ok(description) = ctrl.session_describe_block(&key.session_id, &key.block_id).await else { return };
        let info = &description.payload.block;
        if info.block_id.as_deref() != Some(key.block_id.as_str())
            || info.creator_name != "com.superlogical.fs"
            || info.flavor != "com.superlogical.fs.browser"
            || !description.payload.api.as_ref().is_some_and(|api| api.methods.contains_key("pwd"))
            || current().is_none()
        {
            return;
        }
        let ask = json!({"session_id":key.session_id,"block_id":key.block_id,"method":"pwd"});
        let Ok(pwd) = ctrl.call::<TerminalPwd>("block.method", Some(ask)).await else { return };
        let changed = {
            let Some((_state, mut block)) = current() else { return };
            if pwd.seq < block.metadata.pwd_seq {
                return;
            }
            let changed = pwd.payload.pwd.as_deref().unwrap_or_default() != block.pwd;
            block.metadata_snapshot(Snapshot { pwd: Some(pwd), ..Default::default() });
            changed
        };
        if changed {
            (self.notify)(HubNotice::StateChanged);
        }
    }
}

// The file browser reports its working folder as a file URI. Keep the
// original for the provider and decode a copy only for the labels.
fn browser_folder_label(raw: &str) -> Option<String> {
    if !raw.starts_with("file://") || raw.chars().any(char::is_control) || raw.contains('\\') {
        return None;
    }
    let mut uri = url::Url::parse(raw).ok()?;
    if uri.query().is_some() || uri.fragment().is_some() || uri.path().as_bytes().windows(3).any(|p| p.eq_ignore_ascii_case(b"%2f")) {
        return None;
    }
    // The status line already identifies the connection. Its saved name
    // is more useful than the server's machine name in the URI.
    if uri.has_host() {
        uri.set_host(Some("localhost")).ok()?;
    }
    let path = uri.to_file_path().ok()?.into_os_string().into_string().ok()?;
    (!path.chars().any(char::is_control)).then_some(path)
}

impl BlockRuntime {
    pub(crate) fn folder_label(&self) -> &str {
        if self.creator_name == "com.superlogical.fs" { self.metadata.folder_label.as_deref().unwrap_or(&self.pwd) } else { &self.pwd }
    }

    pub(super) fn shell_provider(&self) -> bool {
        self.is_terminal && matches!(self.creator_name.as_str(), "com.superlogical.terminal" | "")
    }

    pub(super) fn had_resume(&self) -> bool {
        self.metadata.resume.is_some()
    }

    pub fn progress(&self) -> Option<(&str, Option<u8>)> {
        self.metadata.progress.as_ref().map(|(state, percent)| (state.as_str(), *percent))
    }

    pub(super) fn metadata_snapshot(&mut self, update: Snapshot) {
        if let Some(title) = update.title
            && title.seq >= self.metadata.title_seq
        {
            self.metadata.title_seq = title.seq;
            self.metadata.title_owner = title.payload.owner;
            self.title = title.payload.title;
        }
        if let Some(pwd) = update.pwd
            && pwd.seq >= self.metadata.pwd_seq
        {
            self.metadata.pwd_seq = pwd.seq;
            self.metadata.pwd_owner = pwd.payload.owner;
            self.pwd = pwd.payload.pwd.unwrap_or_else(|| self.process.as_ref().and_then(|p| p.foreground.as_ref().or(p.child.as_ref())).and_then(|p| p.cwd.clone()).unwrap_or_default());
            self.metadata.folder_label = browser_folder_label(&self.pwd);
        }
        if let Some(modes) = update.modes
            && self.metadata.modes.as_ref().is_none_or(|old| old.seq <= modes.seq)
        {
            self.metadata.modes = Some(modes);
        }
        if let Some(mut resume) = update.resume
            && self.metadata.resume.as_ref().is_none_or(|old| old.seq <= resume.seq)
        {
            for record in &mut resume.payload {
                record.command = Vec::new();
                record.reported_command = Vec::new();
                record.env = Vec::new();
            }
            self.metadata.resume = Some(resume);
        }
    }

    pub(super) fn foreground_changed(&mut self, seq: u64, payload: &Value) {
        if seq < self.process_seq {
            return;
        }
        if let Some(generation) = payload["generation"].as_u64() {
            if self.metadata.process_generation.is_some_and(|old| generation < old) {
                return;
            }
            self.metadata.process_generation = Some(generation);
        }
        self.process_seq = seq;
        if let Some(cwd) = merge_process(&mut self.process, payload) {
            self.process_folder(seq, cwd);
        }
        self.recompute_activity();
    }

    pub(super) fn process_folder(&mut self, seq: u64, cwd: String) {
        if seq > self.metadata.pwd_seq || self.pwd.is_empty() && seq == self.metadata.pwd_seq {
            self.metadata.pwd_seq = seq;
            self.metadata.pwd_owner = None;
            self.pwd = cwd;
            self.metadata.folder_label = None;
        }
    }

    /// None means an older query lost a race with a later input-mode event.
    pub(super) fn input_mode_at(&mut self, seq: u64, echo: bool, canonical: bool) -> Option<bool> {
        if seq != 0 && seq < self.metadata.input_seq {
            return None;
        }
        self.metadata.input_seq = self.metadata.input_seq.max(seq);
        self.needs_mode_check = false;
        Some(self.set_password_prompt(asks_for_secret(echo, canonical)))
    }

    pub(super) fn metadata_event(&mut self, seq: u64, name: &str, payload: &Value) {
        let mut update = Snapshot::default();
        match name {
            "title_changed" => update.title = serde_json::from_value(payload.clone()).ok().map(|payload| RpcResult { seq, payload }),
            "pwd_changed" => update.pwd = serde_json::from_value(payload.clone()).ok().map(|payload| RpcResult { seq, payload }),
            "program_resume_changed" => {
                update.resume = match payload.get("records") {
                    Some(Value::Null) => Some(RpcResult { seq, payload: Vec::new() }),
                    Some(records) => serde_json::from_value(records.clone()).ok().map(|payload| RpcResult { seq, payload }),
                    None => None,
                };
            }
            "child_exited" if seq >= self.process_seq => {
                let Ok(exit) = serde_json::from_value::<olo_rex_client::LastExit>(payload.clone()) else { return };
                self.process_seq = seq;
                let process = self.process.get_or_insert_with(Default::default);
                process.child = None;
                process.foreground = None;
                process.ancestors = None;
                process.last_exit = Some(exit);
                self.input_ready = false;
                // The data stream still owns the visible final frame and the exit notification.
                self.recompute_activity();
                return;
            }
            "progress_report" if seq >= self.metadata.progress_seq => {
                let Some(state) = payload["state"].as_str() else { return };
                self.metadata.progress = match state {
                    "remove" => None,
                    "set" | "pause" | "error" | "indeterminate" => {
                        let progress = payload["progress"].as_u64().and_then(|n| u8::try_from(n).ok()).filter(|&n| n <= 100);
                        Some((state.to_owned(), progress))
                    }
                    _ => return,
                };
                self.metadata.progress_seq = seq;
            }
            _ => return,
        }
        self.metadata_snapshot(update);
    }
}

// A host may reconnect under the same name. Revoking a permission and
// granting it again also ends requests made under the previous grant.
#[derive(Clone)]
pub(super) struct ClipboardGrant {
    host: String,
    instance: u64,
    control: ControlClient,
    revocations: Option<u64>,
    block: Option<(BlockKey, std::sync::Weak<Mutex<BlockRuntime>>)>,
}

impl ClipboardGrant {
    pub(super) fn capture(state: &Mutex<HubState>, host_key: &str, control: &ControlClient, require_grant: bool, key: Option<&BlockKey>) -> Option<Self> {
        let state = state.lock().unwrap_or_else(|e| e.into_inner());
        let host = state.hosts.get(host_key)?;
        let block = match key {
            Some(key) => Some((key.clone(), Arc::downgrade(state.blocks.get(key)?))),
            None => None,
        };
        let grant = Self { host: host_key.to_owned(), instance: host.host_instance_id, control: control.clone(), revocations: require_grant.then_some(host.client_calls.clipboard_revocations), block };
        grant.allowed(&state).then_some(grant)
    }

    fn allowed(&self, state: &HubState) -> bool {
        let Some(host) = state.hosts.get(&self.host) else { return false };
        host.host_instance_id == self.instance
            && !self.control.is_closed()
            && host.control.as_ref().is_some_and(|live| live.same_connection(&self.control))
            && self.revocations.is_none_or(|n| n == host.client_calls.clipboard_revocations && state.settings.policy_for_host(&self.host, host.is_local).allow_remote_control)
            && self.block.as_ref().is_none_or(|(key, pane)| state.blocks.get(key).is_some_and(|live| pane.ptr_eq(&Arc::downgrade(live))))
    }

    pub(super) fn current(&self, state: &Mutex<HubState>) -> bool {
        self.allowed(&state.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(super) async fn read(self, state: &Arc<Mutex<HubState>>, read: impl FnOnce() -> Result<Option<Vec<u8>>, String> + Send + 'static) -> Option<Value> {
        let (grant, live) = (self.clone(), state.clone());
        let result = tokio::task::spawn_blocking(move || grant.current(&live).then(read)).await;
        let answer = match result {
            Ok(None) => return None,
            Ok(Some(Ok(bytes))) => json!({ "ok": true, "stdout": String::from_utf8_lossy(&bytes.unwrap_or_default()) }),
            Ok(Some(Err(e))) => json!({ "ok": false, "stderr": format!("olo: the clipboard couldn't be read: {e}\n") }),
            Err(e) => json!({ "ok": false, "stderr": format!("olo: the clipboard couldn't be read: {e}\n") }),
        };
        self.current(state).then_some(answer)
    }
}

#[derive(Clone)]
pub(crate) struct ClipboardWrite {
    grant: ClipboardGrant,
    stamp: u64,
    local_copies: u64,
    text: String,
}

impl std::fmt::Debug for ClipboardWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardWrite").finish_non_exhaustive()
    }
}

impl ClipboardWrite {
    pub(super) fn new(grant: ClipboardGrant, text: String) -> Self {
        let stamp = CLIPBOARD_WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_add(1);
        Self { grant, stamp, local_copies: olo_kit::clipboard::copies(), text }
    }

    fn current(&self, state: &Mutex<HubState>) -> bool {
        // Copies from other views in this process also supersede the request.
        self.stamp == CLIPBOARD_WRITES.load(std::sync::atomic::Ordering::Relaxed) && self.local_copies == olo_kit::clipboard::copies() && self.grant.current(state)
    }

    pub(crate) fn into_text(self, hub: &RexHub) -> Option<String> {
        self.current(&hub.state).then_some(self.text)
    }
}

impl RexHubInner {
    pub(super) fn terminal_clipboard(self: &Arc<Self>, host: &str, ctrl: &ControlClient, session_id: String, block_id: String, selection: bool, payload: &Value) {
        let alternate = crate::alternate::profile().is_some();
        if selection && !alternate {
            return;
        }
        let key = BlockKey { host_key: host.into(), session_id, block_id };
        // Legacy Rex accepts OSC 52 from a connected terminal. The alternate
        // client uses the host's clipboard grant for both event sources.
        let Some(grant) = ClipboardGrant::capture(&self.state, host, ctrl, alternate, alternate.then_some(&key)) else { return };
        if let Some(text) = payload["text"].as_str().filter(|s| s.len() as u64 <= CLIPBOARD_MOST) {
            (self.notify)(HubNotice::SetClipboard(ClipboardWrite::new(grant, text.to_owned())));
            return;
        }
        let Some(id) = payload["id"].as_u64() else { return };
        let Some(bytes) = payload["bytes"].as_u64().filter(|&n| n <= CLIPBOARD_MOST) else { return };
        let (ctrl, state, notify) = (ctrl.clone(), self.state.clone(), self.notify.clone());
        let mut write = ClipboardWrite::new(grant, String::new());
        tokio::spawn(async move {
            while write.current(&state) {
                let chunk = if selection {
                    ctrl.terminal_blob_read(&key.session_id, &key.block_id, id, write.text.len()).await
                } else {
                    ctrl.terminal_clipboard_read(&key.session_id, &key.block_id, Some(id), write.text.len()).await
                };
                // The server retains copied text for a limited time. A stale
                // request must not overwrite a newer copy or report its failure.
                let Some(eof) = chunk.ok().and_then(|r| append_clipboard(&mut write.text, id, bytes, &r.payload)) else {
                    if alternate && write.current(&state) {
                        notify(HubNotice::Said(olo_kit::words::tr("The copied text is unavailable. Copy it again.").into()));
                    }
                    return;
                };
                if eof {
                    if write.current(&state) {
                        notify(HubNotice::SetClipboard(write));
                    }
                    return;
                }
            }
        });
    }
}

fn append_clipboard(text: &mut String, id: u64, expected: u64, reply: &BlobReadResponse) -> Option<bool> {
    if reply.id != id || expected > CLIPBOARD_MOST || reply.total as u64 != expected {
        return None;
    }
    let size = text.len().checked_add(reply.data.len())?;
    if size > reply.total || reply.eof != (size == reply.total) || !reply.eof && reply.data.is_empty() {
        return None;
    }
    text.push_str(&reply.data);
    Some(reply.eof)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block() -> BlockRuntime {
        BlockRuntime::new(24, 6, &TerminalTheme::default())
    }

    #[test]
    fn revocation_during_a_clipboard_read_discards_the_reply_even_after_regrant() {
        let hub = RexHub::test_offline(|_| {});
        hub.rt.block_on(async {
            let (ctrl, _requests) = hub.test_requests().await;
            let mut host = HostRuntime::test_connected("work", HashMap::new());
            host.control = Some(ctrl.clone());
            hub.state.lock().unwrap().hosts.insert("work".into(), host);
            let allow = |state: &mut HubState, value| {
                let policy = crate::settings::HostBridgePolicy { allow_remote_control: value, ..Default::default() };
                state.hosts.get_mut("work").unwrap().client_calls.follow_policy(policy.clone());
                state.settings.host_policies.insert("work".into(), policy);
            };
            let capture = || ClipboardGrant::capture(&hub.state, "work", &ctrl, true, None);
            allow(&mut hub.state.lock().unwrap(), true);
            let first = capture().unwrap();
            let answer = first.clone().read(&hub.state, || Ok(Some(b"first".to_vec()))).await.unwrap();
            assert_eq!(answer["stdout"], "first");

            let state = hub.state.clone();
            let pending = first.clone().read(&hub.state, move || {
                let mut state = state.lock().unwrap();
                allow(&mut state, false);
                allow(&mut state, true);
                Ok(Some(b"old".to_vec()))
            });
            assert!(pending.await.is_none());
            assert!(first.read(&hub.state, || panic!("the old grant reached the clipboard again")).await.is_none());
            let fresh = capture().unwrap();
            assert!(fresh.current(&hub.state));
            let (next, _requests) = hub.test_requests().await;
            hub.state.lock().unwrap().hosts.get_mut("work").unwrap().control = Some(next);
            assert!(!fresh.current(&hub.state));
            assert!(capture().is_none());
        });
    }

    #[test]
    fn a_replacement_pane_does_not_inherit_a_pending_clipboard_write() {
        let hub = RexHub::test_offline(|_| {});
        let (ctrl, _requests) = hub.rt.block_on(hub.test_requests());
        let key = BlockKey { host_key: "local".into(), session_id: "s".into(), block_id: "b".into() };
        let mut host = HostRuntime::test_connected("local", HashMap::new());
        host.is_local = true;
        host.control = Some(ctrl.clone());
        hub.state.lock().unwrap().hosts.insert("local".into(), host);
        hub.state.lock().unwrap().blocks.insert(key.clone(), Arc::new(Mutex::new(block())));
        let grant = ClipboardGrant::capture(&hub.state, "local", &ctrl, true, Some(&key)).unwrap();
        assert!(grant.current(&hub.state));
        hub.state.lock().unwrap().blocks.insert(key, Arc::new(Mutex::new(block())));
        assert!(!grant.current(&hub.state));
    }

    #[test]
    fn browser_location_displays_the_path_and_keeps_the_original_file_uri() {
        let mut block = block();
        block.creator_name = "com.superlogical.fs".into();
        let uri = "file://fedora/work/Term%20Project/Caf%C3%A9%20%2520";
        block.metadata_event(11, "pwd_changed", &json!({"pwd":uri}));
        block.metadata_event(10, "pwd_changed", &json!({"pwd":"file:///old"}));
        assert_eq!(block.folder_label(), "/work/Term Project/Café %20");
        assert_eq!(block.pwd, uri);
        block.process_folder(12, "/plain/%20".into());
        assert_eq!(block.folder_label(), "/plain/%20");
        for uri in ["file:///tmp/a%0Aline", "file://host/a%2Fb", "file:///tmp/a?x", "file:///tmp/%ff", "https://example.org/"] {
            assert_eq!(browser_folder_label(uri), None, "{uri}");
        }
    }

    #[test]
    fn a_late_reply_leaves_the_current_title_directory_and_password_prompt_alone() {
        let mut block = block();
        block.metadata_event(7, "title_changed", &json!({"title":"Shell","owner":{"name":"test","pid":123}}));
        block.metadata_event(8, "pwd_changed", &json!({"pwd":"/new"}));
        block.metadata_snapshot(Snapshot {
            title: Some(RpcResult { seq: 6, payload: serde_json::from_value(json!({"title":"Old"})).unwrap() }),
            pwd: Some(RpcResult { seq: 6, payload: serde_json::from_value(json!({"pwd":"/old"})).unwrap() }),
            ..Default::default()
        });
        block.process_folder(7, "/stale".into());
        assert_eq!(block.title, "Shell");
        assert_eq!(block.metadata.title_owner.as_ref().unwrap().pid, 123);
        assert_eq!(block.pwd, "/new");
        block.input_mode_at(12, false, true);
        assert_eq!(block.input_mode_at(11, true, true), None);
        assert!(block.password_prompt);
    }

    #[test]
    fn removal_clears_progress_and_replacing_resume_records_drops_the_old_list() {
        let mut block = block();
        block.metadata_event(3, "progress_report", &json!({"state":"set","progress":70}));
        assert_eq!(block.progress(), Some(("set", Some(70))));
        block.metadata_event(6, "progress_report", &json!({"state":"remove"}));
        block.metadata_event(5, "progress_report", &json!({"state":"error"}));
        assert_eq!(block.progress(), None);
        let record = json!({"owner":{"pid":1,"name":"sample"},"program":"sample","reported_at":"2026-01-02","env":["X=value"],"command":["sample"]});
        block.metadata_event(7, "program_resume_changed", &json!({"records":[record]}));
        let kept = &block.metadata.resume.as_ref().unwrap().payload[0];
        assert!(kept.env.is_empty() && kept.command.is_empty());
        block.metadata_event(8, "program_resume_changed", &json!({"records":[]}));
        assert!(block.metadata.resume.as_ref().unwrap().payload.is_empty());
    }

    #[test]
    fn an_older_foreground_or_snapshot_cannot_revive_an_exited_process() {
        let mut block = block();
        block.input_ready = true;
        block.foreground_changed(4, &json!({"generation":7,"foreground":{"pid":3,"name":"editor","cwd":"/new"}}));
        block.foreground_changed(5, &json!({"generation":6,"foreground":{"pid":3,"name":"old","cwd":"/old"}}));
        assert_eq!(block.pwd, "/new");
        block.metadata_event(6, "child_exited", &json!({"exit_code":1,"error":"stopped"}));
        block.process_snapshot(RpcResult { seq: 5, payload: serde_json::from_value(json!({"child":{"pid":3,"name":"editor"}})).unwrap() });
        assert!(!block.input_ready);
        assert!(block.has_ended());
        let exit = block.process.as_ref().unwrap().last_exit.as_ref().unwrap();
        assert_eq!(exit.error.as_deref(), Some("stopped"));
    }

    #[test]
    fn clipboard_offsets_count_utf8_bytes_and_preserve_the_original_id() {
        let mut text = String::new();
        let mut piece = BlobReadResponse { id: 42, data: "Ω".into(), total: 3, eof: false };
        assert_eq!(append_clipboard(&mut text, 42, 3, &piece), Some(false));
        assert_eq!(text.len(), 2);
        piece.data.clear();
        assert_eq!(append_clipboard(&mut text, 42, 3, &piece), None);
        piece.data = "a".into();
        piece.eof = true;
        assert_eq!(append_clipboard(&mut text, 12, 3, &piece), None);
        assert_eq!(append_clipboard(&mut text, 42, 4, &piece), None);
        assert_eq!(append_clipboard(&mut text, 42, 3, &piece), Some(true));
        assert_eq!(text, "Ωa");
    }
}
