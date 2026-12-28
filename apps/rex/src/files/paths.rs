use super::*;
use olo_rex_client::DirEntry;
use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathAction {
    Change,
    Insert,
    Preview,
}

pub(crate) struct Directory {
    pub(crate) path: String,
    pub(crate) home: String,
    pub(crate) entries: Vec<DirEntry>,
    pub(crate) truncated: bool,
    pub(crate) recent: Vec<String>,
}

const MAX_RECENTS: usize = 16;
const MAX_HISTORY: usize = 128;
const MAX_PATH: usize = 4096;
type History = Vec<(String, String, String)>;

fn recent_paths(host: &str, account: &str, path: Option<&str>) -> Vec<String> {
    static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Some(profile) = crate::alternate::profile() else { return vec![] };
    if !crate::settings::otalk::current().recent_paths() || account.is_empty() {
        return vec![];
    }
    let _guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let file = profile.join("recent-directories.json");
    let mut history = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&file) {
        Ok(f) if f.metadata().is_ok_and(|m| m.is_file() && m.len() <= 1 << 20) => match serde_json::from_reader::<_, History>(f.take(1 << 20)) {
            Ok(rows) => rows,
            Err(_) => return vec![],
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        _ => return vec![],
    };
    if let Some(path) = path.filter(|s| s.len() <= MAX_PATH && s.starts_with('/') && clean(s)) {
        history.retain(|(h, a, p)| h != host || a != account || p != path);
        history.insert(0, (host.into(), account.into(), path.into()));
        history.truncate(MAX_HISTORY);
        if let Ok(bytes) = serde_json::to_vec(&history)
            && bytes.len() <= 1 << 20
        {
            let _ = olo_kit::store::write_private(&file, &bytes);
        }
    }
    history.into_iter().filter(|(h, a, p)| h == host && a == account && clean(p) && p.starts_with('/')).take(MAX_RECENTS).map(|(_, _, p)| p).collect()
}

impl Pane {
    async fn recent(&self, path: Option<String>) -> Vec<String> {
        if !crate::settings::otalk::current().recent_paths() {
            return vec![];
        }
        let account = self.ctrl.capabilities().account().unwrap_or_default();
        let host = self.key.host_key.clone();
        let account = if self.info.host_id.is_empty() { account } else { format!("{}:{}", self.info.host_id, account) };
        tokio::task::spawn_blocking(move || recent_paths(&host, &account, path.as_deref())).await.unwrap_or_default()
    }

    pub(crate) async fn directory(&self, path: String, prefix: String, action: PathAction) -> Result<Directory, String> {
        self.shell_method("list_dir")?;
        if (!path.is_empty() && !clean(&path)) || (!prefix.is_empty() && !leaf(&prefix) && prefix != ".") {
            return Err("Enter a folder and a name prefix.".into());
        }
        let files = action != PathAction::Change;
        let mut listing = self.ctrl.terminal_list_dir(&self.key.session_id, &self.key.block_id, &path, Some(&prefix), files).await.map_err(message)?.payload;
        self.check()?;
        match listing.status.as_str() {
            "ok" if listing.path.starts_with('/') && clean(&listing.path) => {}
            "missing" => return Err("The folder no longer exists.".into()),
            "not_dir" => return Err("Choose a folder.".into()),
            "denied" => return Err("You don’t have permission to read that folder.".into()),
            _ => return Err("The host returned an invalid folder listing.".into()),
        }
        if listing.entries.len() > 2000 {
            return Err("The host returned too many entries. Narrow the name prefix.".into());
        }
        let prefix = prefix.to_lowercase();
        listing.entries.retain(|e| leaf(&e.name) && (!e.file || files) && (prefix.is_empty() || e.name.to_lowercase().starts_with(&prefix)));
        listing.entries.sort_by(|a, b| (a.file, &a.name).cmp(&(b.file, &b.name)));
        if !listing.home.starts_with('/') || !clean(&listing.home) {
            listing.home.clear();
        }
        Ok(Directory { path: listing.path, home: listing.home, entries: listing.entries, truncated: listing.truncated, recent: self.recent(None).await })
    }

    pub(crate) async fn use_path(&self, action: PathAction, path: String, folder: String) -> Result<(), String> {
        self.check()?;
        if !path.starts_with('/') || !clean(&path) {
            return Err("Choose an absolute path on this host.".into());
        }
        match action {
            PathAction::Change => self.insert(path.clone(), true).await?,
            PathAction::Insert => self.insert(format!("{} ", self.quote(&path)), false).await?,
            PathAction::Preview => self.preview(path.clone()).await?,
        }
        self.recent(Some(if action == PathAction::Change { path } else { folder })).await;
        Ok(())
    }

    pub(super) fn quote(&self, path: &str) -> String {
        match self.foreground.as_ref().map(|p| shell_name(&p.name)) {
            Some("fish") => fish_quote(path),
            Some("pwsh" | "powershell") => format!("'{}'", path.replace('\'', "''")),
            _ => shell_quote(path),
        }
    }

    pub(super) async fn input_program(&self) -> Result<TerminalProcessSnapshot, String> {
        self.check()?;
        let current = if self.supports("process") { self.ctrl.terminal_process(&self.key.session_id, &self.key.block_id).await.map_err(message)?.payload } else { TerminalProcessSnapshot::default() };
        let b = self.block.lock().unwrap_or_else(|e| e.into_inner());
        if b.password_prompt || b.copy_mode.is_some() || !b.input_ready || b.has_ended() {
            return Err("The terminal isn’t ready for input.".into());
        }
        if !same_program(self.foreground.as_ref(), current.foreground.as_ref()) {
            return Err("The foreground program changed. Choose the files again.".into());
        }
        Ok(current)
    }

    pub(super) async fn insert(&self, text: String, change: bool) -> Result<(), String> {
        self.shell_method("write")?;
        let hub = crate::ui::the_hub();
        let pane = self.clone();
        let (tx, rx) = oneshot::channel();
        // Share the host's input FIFO. A folder change must never overtake an unanswered keystroke.
        let queued = hub.queue_otalk(&self.key, &self.ctrl, async move {
            let result = async {
                if tx.is_closed() {
                    return Err(CHANGED.into());
                }
                pane.shell_method("write")?;
                let k = &pane.key;
                let process = pane.input_program().await?;
                let input = if change {
                    let mode = pane.ctrl.terminal_input_mode(&k.session_id, &k.block_id).await.map_err(message)?;
                    if !shell_reads(&mode.payload, &process) {
                        return Err("Return to the shell prompt before changing folders.".into());
                    }
                    let shell = &process.foreground.as_ref().ok_or(CHANGED)?.name;
                    folder_command(shell, &text)?
                } else {
                    text
                };
                pane.check()?;
                if tx.is_closed() {
                    return Err(CHANGED.into());
                }
                pane.permit.begin()?;
                if pane.supports("input") {
                    let part = olo_rex_client::InputPart::Paste(input);
                    pane.ctrl.terminal_input(&k.session_id, &k.block_id, &[part]).await.map_err(message)?;
                } else {
                    pane.ctrl.terminal_write(&k.session_id, &k.block_id, &input).await.map_err(message)?;
                }
                Ok::<(), String>(())
            }
            .await;
            let _ = tx.send(result);
        });
        if !queued {
            return Err("The terminal isn’t ready for input.".into());
        }
        rx.await.map_err(|_| CHANGED)?
    }
}

fn same_program(was: Option<&olo_rex_client::ProcessInfo>, now: Option<&olo_rex_client::ProcessInfo>) -> bool {
    match (was, now) {
        (Some(a), Some(b)) => a.pid != 0 && a.pid == b.pid && a.user_id == b.user_id && a.name == b.name && a.path == b.path && a.script == b.script,
        (None, None) => true,
        _ => false,
    }
}

fn shell_name(shell: &str) -> &str {
    shell.rsplit('/').next().unwrap_or_default().trim_start_matches('-')
}

fn fish_quote(path: &str) -> String {
    format!("'{}'", path.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn folder_command(shell: &str, path: &str) -> Result<String, String> {
    if !clean(path) || !path.starts_with('/') {
        return Err("Choose an absolute folder path.".into());
    }
    let name = shell_name(shell);
    let arg = match name {
        "bash" | "zsh" | "sh" | "ksh" | "dash" | "ash" => shell_quote(path),
        "fish" => fish_quote(path),
        _ => return Err("Rex can’t change folders in this program. Use Insert Path instead.".into()),
    };
    Ok(format!("cd {arg}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_programs_without_replacing_the_pane_invalidates_insertion() {
        let a = olo_rex_client::ProcessInfo { pid: 23, name: "bash".into(), ..Default::default() };
        let mut b = a.clone();
        assert!(same_program(Some(&a), Some(&b)));
        b.pid += 1;
        assert!(!same_program(Some(&a), Some(&b)));
        b.pid = a.pid;
        b.name = "vim".into();
        assert!(!same_program(Some(&a), Some(&b)));
        assert!(!same_program(Some(&a), None));
    }

    #[test]
    fn folder_change_is_a_distinct_shell_operation() {
        assert_eq!(folder_command("-bash", "/new folder/it's").unwrap(), "cd '/new folder/it'\\''s'");
        assert_eq!(folder_command("fish", "/a\\b's").unwrap(), "cd '/a\\\\b\\'s'");
        for path in ["relative", "/a\rb", "/a\u{202e}b"] {
            assert!(folder_command("bash", path).is_err());
        }
        assert!(folder_command("vim", "/path").is_err());
    }
}
