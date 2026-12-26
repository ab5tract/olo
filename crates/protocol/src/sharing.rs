//! What olo-portal is sharing: a small JSON file in the runtime directory
//! (per display), rewritten on every change and gone when nothing is
//! shared, which Deskbar's tray shows with Stop (`olo-portal --stop
//! SESSION`).

use std::{io::Read as _, os::unix::fs::OpenOptionsExt as _, path::Path};

use serde::{Deserialize, Serialize};

const MAX_STATE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SharingState {
    /// olo-portal's process: a file it left behind when it died (its
    /// shares with it) is no one's.
    pub pid: u32,
    pub shares: Vec<Share>,
}

/// One app's share.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Share {
    /// The portal session (its object path), which Stop names.
    pub session: String,
    /// Who is sharing ("" when the portal couldn't tell).
    pub app: String,
    /// What is shared, as people call it ("Studio Display").
    pub screens: Vec<String>,
    /// Since when, seconds since the epoch.
    pub since: u64,
    /// The windows of it that are windows (app_server's ids).
    pub windows: Vec<u64>,
    /// What of the computer it controls ("keyboard", "pointer", "touch
    /// screen"; the RemoteDesktop portal), or nothing (a share alone).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub control: Vec<String>,
}

impl SharingState {
    pub fn path() -> std::path::PathBuf {
        crate::runtime::state_dir().join(format!("sharing-{}.json", olo_xdg::display_name()))
    }

    /// What is shared now (nothing, if the portal that wrote it is gone).
    pub fn load() -> SharingState {
        Self::load_from(&Self::path())
    }

    fn load_from(path: &Path) -> SharingState {
        let state = read_state(path).unwrap_or_default();
        if state.pid != 0 && !Path::new(&format!("/proc/{}", state.pid)).exists() {
            return SharingState::default();
        }
        state
    }

    /// Write it (atomically), or remove the file when nothing is shared.
    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if self.shares.is_empty() {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let tmp = path.with_extension("json.part");
        std::fs::write(&tmp, serde_json::to_vec(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, &path)
    }

    /// "Studio Display with Google Chrome": what a share is, said ("Studio
    /// Display and control with Chrome Remote Desktop", "control of your
    /// keyboard and pointer with Deskflow").
    pub fn describe(share: &Share) -> String {
        let screens = match share.screens.as_slice() {
            [] => None,
            [one] => Some(one.clone()),
            many => Some(format!("{} screens", many.len())),
        };
        let what = match (screens, share.control.is_empty()) {
            (Some(s), true) => s,
            (None, true) => "your screen".to_owned(),
            (Some(s), false) => format!("{s} and control"),
            (None, false) => format!("control of your {}", and_list(&share.control)),
        };
        if share.app.is_empty() { what } else { format!("{what} with {}", share.app) }
    }
}

// Notifications reads this file for every incoming note. A FIFO must
// never make it wait for a writer. Limit the read even if the file grows.
fn read_state(path: &Path) -> Option<SharingState> {
    let file = std::fs::File::options().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_NOCTTY).open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_STATE_BYTES {
        return None;
    }
    let mut json = String::with_capacity(meta.len() as usize);
    file.take(MAX_STATE_BYTES + 1).read_to_string(&mut json).ok()?;
    if json.len() as u64 > MAX_STATE_BYTES {
        return None;
    }
    serde_json::from_str(&json).ok()
}

impl SharingState {
    /// What a share is, as a sentence for Deskbar ("Sharing Studio Display
    /// with Google Chrome", "Deskflow is controlling your keyboard and
    /// pointer", "Zoom sees Studio Display and controls your pointer").
    pub fn said(share: &Share) -> String {
        if share.control.is_empty() {
            return format!("Sharing {}", Self::describe(share));
        }
        let who = if share.app.is_empty() { "An app" } else { share.app.as_str() };
        let control = and_list(&share.control);
        match share.screens.as_slice() {
            [] => format!("{who} is controlling your {control}"),
            [one] => format!("{who} sees {one} and controls your {control}"),
            many => format!("{who} sees {} screens and controls your {control}", many.len()),
        }
    }
}

/// "a, b and c".
pub fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fifo_cannot_hold_up_notifications() {
        use std::{ffi::CString, sync::mpsc, time::Duration};

        const HANG_GUARD: Duration = Duration::from_secs(10);
        let dir = crate::test_dir::new("sharing-");
        let path = dir.path().join("sharing.json");
        let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: The name is NUL-terminated and points inside this test's directory.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (send, result) = mpsc::channel();
        let fifo = path.clone();
        let reader = std::thread::spawn(move || {
            let _ = send.send(SharingState::load_from(&fifo));
        });
        let state = result.recv_timeout(HANG_GUARD).unwrap_or_else(|e| {
            // Let a blocked reader finish before the test removes the FIFO.
            let _writer = std::fs::File::options().read(true).write(true).open(&path);
            panic!("waiting for a writer on the sharing FIFO: {e}");
        });
        reader.join().unwrap();
        assert_eq!(state, SharingState::default());
    }

    #[test]
    fn only_a_regular_file_from_a_live_portal_reports_shares() {
        let dir = crate::test_dir::new("sharing-");
        let path = dir.path().join("sharing.json");
        let state = SharingState { pid: std::process::id(), shares: vec![Share { app: "Studio".into(), ..Share::default() }] };
        std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(SharingState::load_from(&path), state);

        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(SharingState::load_from(&link), SharingState::default());
        // The extra space makes a valid JSON document too large for a state file.
        let mut padded = serde_json::to_vec(&state).unwrap();
        padded.resize(MAX_STATE_BYTES as usize + 1, b' ');
        std::fs::write(&path, padded).unwrap();
        assert_eq!(SharingState::load_from(&path), SharingState::default());
        std::fs::write(&path, serde_json::to_vec(&SharingState { pid: u32::MAX, ..state }).unwrap()).unwrap();
        assert_eq!(SharingState::load_from(&path), SharingState::default());
    }

    #[test]
    fn a_share_said() {
        let s = Share { session: "/s".into(), app: "Google Chrome".into(), screens: vec!["Studio Display".into()], since: 0, windows: Vec::new(), control: Vec::new() };
        assert_eq!(SharingState::describe(&s), "Studio Display with Google Chrome");
        let s = Share { app: String::new(), screens: vec!["A".into(), "B".into()], ..s };
        assert_eq!(SharingState::describe(&s), "2 screens");
        // Control too, or alone.
        let s = Share { app: "Deskflow".into(), screens: vec!["Studio Display".into()], control: vec!["keyboard".into(), "pointer".into()], ..s };
        assert_eq!(SharingState::describe(&s), "Studio Display and control with Deskflow");
        let s = Share { screens: Vec::new(), ..s };
        assert_eq!(SharingState::describe(&s), "control of your keyboard and pointer with Deskflow");
        assert_eq!(SharingState::said(&s), "Deskflow is controlling your keyboard and pointer");
        let s = Share { screens: vec!["Studio Display".into()], ..s };
        assert_eq!(SharingState::said(&s), "Deskflow sees Studio Display and controls your keyboard and pointer");
    }
}
