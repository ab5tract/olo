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

impl BlockRuntime {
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

impl RexHubInner {
    pub(super) fn terminal_clipboard(self: &Arc<Self>, host: &str, ctrl: &ControlClient, session_id: String, block_id: String, selection: bool, payload: &Value) {
        let alternate = crate::alternate::profile().is_some();
        if selection && !alternate {
            return;
        }
        let key = BlockKey { host_key: host.into(), session_id, block_id };
        let allowed = move |state: &HubState, ctrl: &ControlClient, key: &BlockKey| {
            let Some(host) = state.hosts.get(&key.host_key) else { return false };
            // Legacy Rex accepts OSC 52 from a connected terminal. The alternate
            // client uses the host's clipboard grant for both event sources.
            host.control.as_ref().is_some_and(|live| live.same_connection(ctrl))
                && (!alternate || state.blocks.contains_key(key) && state.settings.policy_for_host(&key.host_key, host.is_local).allow_remote_control)
        };
        if !allowed(&self.state.lock().unwrap_or_else(|e| e.into_inner()), ctrl, &key) {
            return;
        }
        let stamp = CLIPBOARD_WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        if let Some(text) = payload["text"].as_str().filter(|s| s.len() as u64 <= CLIPBOARD_MOST) {
            (self.notify)(HubNotice::SetClipboard(text.to_owned()));
            return;
        }
        let Some(id) = payload["id"].as_u64() else { return };
        let Some(bytes) = payload["bytes"].as_u64().filter(|&n| n <= CLIPBOARD_MOST) else { return };
        let (ctrl, state, notify) = (ctrl.clone(), self.state.clone(), self.notify.clone());
        tokio::spawn(async move {
            let current = || CLIPBOARD_WRITES.load(std::sync::atomic::Ordering::Relaxed) == stamp && allowed(&state.lock().unwrap_or_else(|e| e.into_inner()), &ctrl, &key);
            let mut text = String::new();
            while current() {
                let chunk = if selection {
                    ctrl.terminal_blob_read(&key.session_id, &key.block_id, id, text.len()).await
                } else {
                    ctrl.terminal_clipboard_read(&key.session_id, &key.block_id, Some(id), text.len()).await
                };
                let Ok(chunk) = chunk else { return };
                let Some(eof) = append_clipboard(&mut text, id, bytes, &chunk.payload) else { return };
                if eof {
                    if current() {
                        notify(HubNotice::SetClipboard(text));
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
