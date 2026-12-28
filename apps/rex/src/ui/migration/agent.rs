//! Install one reviewed skill. The kit publishes it only under a free name.
use olo_kit_base::files::{
    Identity,
    entry::{Entry, Held, System},
};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

pub(super) const SKILL: &str = include_str!("olo-rex.md");
const NAMING: &str = include_str!("session-labels.md");

pub(super) fn instructions(name_sessions: bool) -> String {
    if name_sessions { format!("{SKILL}\n{NAMING}") } else { SKILL.to_owned() }
}

#[derive(Clone, Debug)]
pub(super) struct Target {
    pub name: String,
    pub folder: PathBuf,
    pub available: bool,
    pub installed_names: Option<bool>,
}

impl Target {
    pub fn names(&self, draft: bool) -> bool {
        self.installed_names.unwrap_or(self.available && draft)
    }
}

#[derive(Debug, Clone)]
pub(super) struct Installation {
    target: Target,
    id: Identity,
    name_sessions: bool,
    made: Vec<(PathBuf, u64, u64)>,
}

fn plain_dir(path: &Path) -> bool {
    path.is_absolute() && path.canonicalize().is_ok_and(|p| p == path) && path.is_dir()
}

fn target(name: String, root: PathBuf) -> Target {
    let folder = root.join("skills/olo-rex");
    let available =
        fs::symlink_metadata(&folder).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) && folder.ancestors().skip(1).find(|p| fs::symlink_metadata(p).is_ok()).is_some_and(plain_dir);
    let installed_names = if available { None } else { installed_names(&folder) };
    Target { name, folder, available, installed_names }
}

// A match describes the existing instructions. Only the window that
// installed the file gets a receipt for Undo.
fn installed_names(folder: &Path) -> Option<bool> {
    let entry = entry(folder).ok()?;
    let Held::File(id) = entry.look().ok()? else { return None };
    let naming = if id.size == SKILL.len() as u64 {
        false
    } else if id.size == (SKILL.len() + 1 + NAMING.len()) as u64 {
        true
    } else {
        return None;
    };
    let file = entry.read_file().ok()?;
    let meta = file.metadata().ok()?;
    if meta.nlink() != 1 || Identity::of(&meta) != id {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(id.size + 1).read_to_end(&mut bytes).ok()?;
    if bytes != instructions(naming).as_bytes() || entry.in_its_folder().is_err() || entry.look().ok()? != Held::File(id) {
        return None;
    }
    Some(naming)
}

pub(super) fn detect(home: &Path, claude: Option<PathBuf>, codex: Option<PathBuf>, opencode: Option<PathBuf>) -> Vec<Target> {
    let mut targets = Vec::new();
    if !plain_dir(home) {
        return targets;
    }
    let claude = claude.unwrap_or_else(|| home.join(".claude"));
    if plain_dir(&claude) {
        targets.push(target("Claude Code".into(), claude));
    }
    let mut shared = Vec::new();
    let codex = codex.unwrap_or_else(|| home.join(".codex"));
    if plain_dir(&codex) {
        if codex == home.join(".codex") {
            shared.push("Codex");
        } else {
            targets.push(target("Codex".into(), codex));
        }
    }
    if plain_dir(&home.join(".gemini")) {
        shared.push("Antigravity");
    }
    if plain_dir(&opencode.unwrap_or_else(|| home.join(".config/opencode"))) {
        shared.push("OpenCode");
    }
    if plain_dir(&home.join(".pi/agent")) {
        shared.push("Pi");
    }
    if !shared.is_empty() {
        targets.push(target(shared.join(", "), home.join(".agents")));
    }
    targets
}

fn clean(made: &[(PathBuf, u64, u64)]) {
    for (path, dev, ino) in made.iter().rev() {
        if plain_dir(path) && fs::symlink_metadata(path).is_ok_and(|m| m.dev() == *dev && m.ino() == *ino) {
            // A folder with any later additions stays.
            let _ = fs::remove_dir(path);
        }
    }
}

fn entry(folder: &Path) -> Result<Entry, String> {
    let entry = Entry::leaf(folder, "SKILL.md".as_ref()).map_err(|e| e.to_string())?;
    if entry.folder() != folder {
        return Err("The skills folder changed. Review the destination again.".into());
    }
    Ok(entry)
}

impl Target {
    pub fn install(self, name_sessions: bool) -> Result<Installation, String> {
        const TAKEN: &str = "The skill folder is already in use. Rex left it alone.";
        if !self.available {
            return Err(TAKEN.into());
        }
        let mut made = Vec::new();
        let mut write = || -> Result<Identity, String> {
            // Only the account's shared folder, skills directory and this skill may be new.
            let dirs: Vec<_> = self.folder.ancestors().take(3).collect();
            for &dir in dirs.iter().rev() {
                if dir != self.folder && plain_dir(dir) {
                    continue;
                }
                if !dir.parent().is_some_and(plain_dir) {
                    return Err("Choose a local skills folder without symbolic links.".into());
                }
                fs::DirBuilder::new().mode(0o700).create(dir).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { TAKEN.to_owned() } else { e.to_string() })?;
                let meta = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
                if !meta.is_dir() {
                    return Err(TAKEN.into());
                }
                made.push((dir.to_owned(), meta.dev(), meta.ino()));
            }
            let entry = entry(&self.folder)?;
            let mut draft = entry.draft(0o600).map_err(|e| e.to_string())?;
            draft.file().write_all(instructions(name_sessions).as_bytes()).map_err(|e| e.to_string())?;
            let id = draft.seal(None).map_err(|e| e.to_string())?;
            entry.put_new(draft, &System).map_err(|_| "Rex couldn’t add the skill under a new name.")?;
            Ok(id)
        };
        let id = match write() {
            Ok(id) => id,
            Err(e) => {
                clean(&made);
                return Err(e);
            }
        };
        Ok(Installation { target: self, id, name_sessions, made })
    }
}

impl Installation {
    pub fn undo(&self) -> Result<(), String> {
        const CHANGED: &str = "The skill changed after setup. Rex left the file alone.";
        let entry = entry(&self.target.folder)?;
        if entry.look().ok() != Some(Held::File(self.id)) {
            return Err(CHANGED.into());
        }
        let expected = instructions(self.name_sessions);
        let mut bytes = Vec::new();
        entry.read_file().map_err(|e| e.to_string())?.take(expected.len() as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes != expected.as_bytes() || entry.in_its_folder().is_err() || entry.look().ok() != Some(Held::File(self.id)) {
            return Err(CHANGED.into());
        }
        fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
        clean(&self.made);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn setup_is_opt_in_shared_and_reversible() {
        let dir = tempfile::tempdir_in("/var/tmp").unwrap();
        let home = dir.path();
        for name in [".codex", ".gemini", ".claude"] {
            fs::create_dir(home.join(name)).unwrap();
        }
        fs::write(home.join(".claude/settings.md"), "mine").unwrap();
        let mut agents = detect(home, None, None, None);
        assert_eq!(agents.len(), 2);
        assert!(!home.join(".agents").exists());
        let shared = agents.pop().unwrap();
        assert_eq!(shared.name, "Codex, Antigravity");
        let path = shared.folder.join("SKILL.md");
        let receipt = shared.clone().install(false).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), SKILL);
        assert!(shared.install(false).is_err());
        receipt.undo().unwrap();
        assert!(!home.join(".agents").exists());
        assert_eq!(fs::read_to_string(home.join(".claude/settings.md")).unwrap(), "mine");
    }

    #[test]
    fn setup_preserves_personal_files_links_and_later_edits() {
        let dir = tempfile::tempdir_in("/var/tmp").unwrap();
        let home = dir.path();
        let base = home.join("private");
        fs::create_dir(&base).unwrap();
        let target = detect(home, Some(base.clone()), None, None).pop().unwrap();
        let path = target.folder.join("SKILL.md");
        fs::create_dir_all(&target.folder).unwrap();
        fs::write(&path, "personal").unwrap();
        assert!(target.clone().install(false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "personal");
        assert!(!detect(home, Some(base), None, None).pop().unwrap().available);
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&target.folder).unwrap();
        symlink(home, &target.folder).unwrap();
        assert!(target.clone().install(false).is_err());
        assert!(!home.join("SKILL.md").exists());
        fs::remove_file(&target.folder).unwrap();
        let receipt = target.install(false).unwrap();
        fs::write(&path, "edited").unwrap();
        assert!(receipt.undo().is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "edited");
    }

    #[test]
    fn reopening_a_known_skill_shows_its_naming_choice_without_enabling_install() {
        let dir = tempfile::tempdir_in("/var/tmp").unwrap();
        let home = dir.path();
        fs::create_dir(home.join(".codex")).unwrap();
        let scan = || detect(home, None, None, None).pop().unwrap();
        let empty = scan();
        assert!(empty.available && empty.names(true) && !empty.names(false));
        let path = empty.folder.join("SKILL.md");
        fs::create_dir_all(&empty.folder).unwrap();
        for names in [false, true] {
            let expected = instructions(names);
            fs::write(&path, &expected).unwrap();
            let existing = scan();
            assert!(!existing.available);
            assert_eq!(existing.installed_names, Some(names));
            assert_eq!(existing.names(!names), names);
            assert!(existing.install(!names).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);

            let mut edited = expected.into_bytes();
            edited[0] ^= 1;
            fs::write(&path, &edited).unwrap();
            assert_eq!(scan().installed_names, None);
            assert_eq!(fs::read(&path).unwrap(), edited);
        }
        let copy = home.join("copy");
        fs::write(&copy, instructions(true)).unwrap();
        fs::remove_file(&path).unwrap();
        fs::hard_link(&copy, &path).unwrap();
        assert_eq!(scan().installed_names, None);
        fs::remove_file(&path).unwrap();
        symlink(&copy, &path).unwrap();
        let linked = scan();
        assert!(!linked.available && !linked.names(true) && linked.installed_names.is_none());
    }

    #[test]
    fn opencode_and_pi_share_one_reviewed_skill_and_naming_starts_off() {
        let dir = tempfile::tempdir_in("/var/tmp").unwrap();
        let home = dir.path();
        let custom = home.join("configured");
        fs::create_dir_all(home.join(".config/opencode")).unwrap();
        assert_eq!(detect(home, None, None, None)[0].name, "OpenCode");
        assert!(detect(home, None, None, Some(custom.clone())).is_empty());
        fs::create_dir(&custom).unwrap();
        fs::create_dir_all(home.join(".pi/agent")).unwrap();
        let agents = detect(home, None, None, Some(custom));
        let [agent] = &agents[..] else { panic!("Expected one shared skill") };
        assert_eq!(agent.name, "OpenCode, Pi");
        assert!(!instructions(false).contains("session rename"));
        let path = agent.folder.join("SKILL.md");
        let receipt = agent.clone().install(true).unwrap();
        assert!(instructions(true).contains("session rename"));
        assert_eq!(fs::read_to_string(&path).unwrap(), instructions(true));
        receipt.undo().unwrap();
        assert!(!path.exists());
        let receipt = agent.clone().install(true).unwrap();
        fs::write(&path, instructions(false)).unwrap();
        assert!(receipt.undo().is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), instructions(false));
    }
}
