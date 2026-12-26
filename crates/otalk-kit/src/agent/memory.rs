//! Resume keeps only the identity of a tab. Prompts, terminal contents
//! and working directories never go into this index.

use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};

use super::{
    Request,
    local::{Harness, Target},
};

#[derive(Clone)]
pub(super) struct Files {
    folder: PathBuf,
    tab: String,
    split: &'static str,
}

impl Files {
    pub fn new(request: &Request, companion: &str) -> Self {
        Self { folder: request.profile.join("agent-tabs"), tab: blake3::hash(request.id.as_bytes()).to_hex().to_string(), split: if companion == "Preview" { "new-width" } else { "ask-width" } }
    }

    fn private(&self) -> Result<()> {
        let info = fs::symlink_metadata(&self.folder)?;
        ensure!(
            info.is_dir() && info.uid() == rustix::process::geteuid().as_raw() && info.mode() & 0o077 == 0 && self.folder.canonicalize()? == self.folder,
            "Check the permissions of the agent-tabs folder in this profile."
        );
        Ok(())
    }

    fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        self.private().ok()?;
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(self.folder.join(name)).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > 8192 || meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(8193).read_to_end(&mut bytes).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn save(&self, name: &str, value: impl Serialize) -> Result<()> {
        if !self.folder.try_exists()? {
            // Another request can create the folder while this one opens.
            if let Err(e) = DirBuilder::new().mode(0o700).create(&self.folder)
                && e.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
        }
        self.private()?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.folder)?;
        temp.write_all(&serde_json::to_vec(&value)?)?;
        temp.persist(self.folder.join(Path::new(name)))?;
        Ok(())
    }

    pub fn load(&self) -> (Option<Target>, Option<Harness>, Option<f32>) {
        (self.read(&self.tab), self.read("agent"), self.read::<f32>(self.split).filter(|n| n.is_finite() && (0.05..=0.95).contains(n)))
    }

    pub fn remember(&self, target: &Target) -> Result<()> {
        self.save(&self.tab, target)?;
        self.save("agent", target.harness)
    }

    pub fn width(&self, fraction: f32) {
        let _ = self.save(self.split, fraction);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_request_cannot_redirect_session_preferences() {
        let profile = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let request = Request {
            launch: std::sync::Arc::new(|| unreachable!()),
            handoff: olo_rex_manage::Otalk { folder: outside.path().into(), title: "Hours".into(), prompt: "Details".into() },
            id: "/../escape".into(),
            profile: profile.path().to_owned(),
        };
        let files = Files::new(&request, "Review");
        assert_eq!(files.tab.len(), 64);
        symlink(outside.path(), &files.folder).unwrap();
        assert!(files.save("agent", Harness::Claude).is_err());
        assert!(outside.path().read_dir().unwrap().next().is_none());
        fs::remove_file(&files.folder).unwrap();
        files.save("agent", Harness::Pi).unwrap();
        files.width(0.6);
        assert_eq!(files.load().1, Some(Harness::Pi));
        assert_eq!(files.load().2, Some(0.6));
        assert_eq!(Files::new(&request, "Preview").load().2, None);
    }
}
