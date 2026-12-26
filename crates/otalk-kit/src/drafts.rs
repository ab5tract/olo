//! The kit removes its transient restore file before opening the next
//! window. Keep an authorized draft across a crash in that interval.

use std::{
    fs::{DirBuilder, File},
    io::{self, Write},
    os::unix::fs::DirBuilderExt,
    path::Path,
};

use crate::{Options, Snapshot, access::Denied, author};

pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    if !folder.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("Choose a folder for window drafts."));
    }
    let directory = File::open(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    directory.sync_all()?;
    if let Some(parent) = folder.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

impl Options {
    /// Runs on the kit's upgrade thread after each looper has supplied its
    /// snapshot. A full profile must not break the separate kit handoff.
    pub(crate) fn handoff(&self, mut windows: Vec<String>) -> Option<String> {
        if self.private || self.preview {
            return None;
        }
        windows.retain(|data| {
            let Ok(saved) = serde_json::from_str::<Snapshot>(data) else {
                return self.authoring.as_ref().is_some_and(|(_, id)| serde_json::from_str::<author::Work>(data).is_ok_and(|work| work.app == *id));
            };
            if saved.app != self.app_id || saved.version != 1 {
                return false;
            }
            if let Some(denial) = Denied::check(self.access.as_deref(), saved.revision.as_deref().unwrap_or_default()) {
                if denial.confirmed() {
                    self.forget(saved.window);
                }
                return false;
            }
            if let Some(path) = self.draft_path(saved.window)
                && let Err(error) = replace(&path, data.as_bytes())
            {
                eprintln!("Could not save the window draft before restart. {error}");
            }
            true
        });
        serde_json::to_string(&windows).ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use super::*;
    use crate::{AccessRequest, Desktop};

    fn desktop() -> Desktop {
        Desktop::new::<otalk_sandbox::Runtime>("specimen", "Sample", || unreachable!())
    }

    fn draft(id: u64) -> String {
        serde_json::json!({
            "app":"specimen","window":id,"version":1,"revision":"a",
            "size":[400, 300],"state":{"note":"Dock 18"},"inputs":{},"scroll":{}
        })
        .to_string()
    }

    #[test]
    fn both_drafts_survive_claiming_the_transient_handoff() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("drafts");
        let allowed = Arc::new(AtomicBool::new(true));
        let gate = allowed.clone();
        let app = desktop().drafts(&folder).access_check(move || Ok((!gate.load(Ordering::Acquire)).then(|| AccessRequest { operation: "read".into(), reason: "Expired".into() }))).options;
        let path = app.draft_path(1).unwrap();
        replace(&path, b"Dock 17")?;
        let windows = vec![draft(1), draft(2)];
        let carried = app.handoff(windows.clone()).unwrap();
        assert_eq!(serde_json::from_str::<Vec<String>>(&carried)?, windows);
        drop(carried);
        for id in [1, 2] {
            assert_eq!(std::fs::read_to_string(app.draft_path(id).unwrap())?, draft(id));
        }
        allowed.store(false, Ordering::Release);
        assert_eq!(app.handoff(windows).as_deref(), Some("[]"));
        assert_eq!(std::fs::read_dir(folder)?.count(), 0);
        Ok(())
    }

    #[test]
    fn a_disconnected_service_withholds_the_new_draft_and_keeps_the_previous_copy() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let app = desktop().drafts(dir.path()).access_check(|| anyhow::bail!("Service disconnected.")).options;
        let path = app.draft_path(1).unwrap();
        let prior = draft(1).replace("Dock 18", "Dock 17");
        replace(&path, prior.as_bytes())?;
        assert_eq!(app.handoff(vec![draft(1)]).as_deref(), Some("[]"));
        assert_eq!(std::fs::read_to_string(path)?, prior);
        Ok(())
    }

    #[test]
    fn failure_to_write_a_draft_keeps_the_kit_handoff_and_protected_windows_keep_neither() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("drafts");
        for app in [desktop().private(true), desktop().preview()] {
            assert!(app.drafts(&folder).options.handoff(vec![draft(1)]).is_none());
            assert!(!folder.try_exists()?);
        }
        std::fs::write(&folder, "Occupied")?;
        let carried = desktop().drafts(&folder).options.handoff(vec![draft(1)]).unwrap();
        assert_eq!(serde_json::from_str::<Vec<String>>(&carried)?, vec![draft(1)]);
        assert_eq!(std::fs::read_to_string(folder)?, "Occupied");
        Ok(())
    }
}
