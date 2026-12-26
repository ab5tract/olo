//! Ask Olo Rex Client to show a request. The picker chooses the tab and
//! the owner submits the reviewed text in the agent's terminal.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use olo_rex_manage::Otalk;
use otalk_kit::ChangeRequest;

use crate::{
    new_app::Stage,
    profile::{self, Profile},
};

const SKILL: &[u8] = include_bytes!("../../../.claude/skills/otalk/SKILL.md");

// An existing agent might have started before the skill was installed.
// Give it the exact same file as an agent started in this folder.
fn skill(folder: &Path) -> Result<PathBuf> {
    profile::private(folder)?;
    ensure!(folder.canonicalize()? == folder, "The agent folder moved.");
    for root in [".agents", ".claude"] {
        let mut dir = folder.to_owned();
        for part in [root, "skills", "otalk"] {
            dir.push(part);
            profile::private(&dir)?;
        }
        let file = dir.join("SKILL.md");
        if !file.try_exists()?
            && let Err(e) = profile::export(&file, SKILL)
            && !file.try_exists()?
        {
            return Err(e);
        }
        ensure!(profile::read(&file, SKILL.len() as u64)? == SKILL, "The otalk skill in {} changed. Check the folder before trying again.", dir.display());
    }
    Ok(folder.join(".agents/skills/otalk/SKILL.md"))
}

// These are examples in the review text. The launcher passes arguments
// directly and never evaluates a command from the request.
fn quoted(path: &Path) -> Result<String> {
    let path = path.to_str().context("The agent needs a UTF-8 path.")?;
    ensure!(!path.chars().any(char::is_control), "Choose a path without control characters.");
    Ok(format!("'{}'", path.replace('\'', "'\\''")))
}

fn request(title: String, folder: PathBuf, prompt: String) -> Result<Otalk> {
    let prompt = prompt.replace("\r\n", "\n").replace('\t', "    ");
    let request = Otalk { title: if title.len() <= 100 { title } else { "otalk request".into() }, folder, prompt };
    request.validate().map_err(anyhow::Error::msg)?;
    Ok(request)
}

fn change_request(profile: &Profile, name: &str, app: &str, ask: &ChangeRequest) -> Result<Otalk> {
    let work = profile.root.join("rex");
    profile::private(&work)?;
    let folder = work.join(&blake3::hash(SKILL).to_hex()[..16]);
    let guide = quoted(&skill(&folder)?)?;
    let executable = quoted(&std::env::current_exe()?)?;
    let root = quoted(&profile.root)?;
    let rule = ask.rule.as_deref().map_or(String::new(), |r| format!(" Selected rule: {r}."));
    let prompt = format!(
        "Propose a change to {name} in otalk.\n\n{}\n\nRead the otalk skill at {guide}.\n\
         Run {executable} guide api and use {executable} --profile {root} client.\n\
         Use requests for app {app}. Answer request {} at revision {}.{rule} Stop if it is no longer pending.\n\
         Read only the source you need. Use batch, check result.valid and inspect preview. Send the checked draft with reply. \
         Leave comparison and activation to me. Do not read personal records, apply changes or grant access.",
        ask.text, ask.id, ask.base
    );
    request(format!("{name} change"), folder, prompt)
}

fn app_request(stage: &Stage) -> Result<Otalk> {
    let guide = match skill(&stage.root) {
        Ok(file) => file,
        // A draft can still have the previous pilot's skill. Keep the
        // original files and point this prompt at the current version.
        Err(_) => skill(&stage.root.join(format!(".otalk-skill-{}", &blake3::hash(SKILL).to_hex()[..16])))?,
    };
    let guide = quoted(&guide)?;
    let executable = quoted(&std::env::current_exe()?)?;
    let root = quoted(&stage.root)?;
    let prompt = format!(
        "Build “{}” as a new native otalk app.\n\n{}\n\nRead the otalk skill at {guide}.\n\
         Use otalk={executable} and stage={root}.\n\
         Run \"$otalk\" guide. Edit the starter in \"$stage/source\" and its checks. Keep its ID, publisher and name.\n\
         Run \"$otalk\" --profile \"$stage\" preview-app {} and inspect checks and preview.view. Repair any errors.\n\
         When ready, run \"$otalk\" --profile \"$stage\" submit-app {} and stop. I will review and install it in New App. Do not install it or grant access.",
        stage.name, stage.text, stage.id, stage.id
    );
    request(format!("New app · {}", stage.name), stage.root.clone(), prompt)
}

fn cancelled(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Acquire), "The otalk request was cancelled.");
    Ok(())
}

fn choose(request: Otalk, cancel: &AtomicBool) -> Result<()> {
    cancelled(cancel)?;
    let socket = olo_rex_manage::socket_path();
    ensure!(
        socket.is_absolute() && (std::env::var_os("OLO_REX_MANAGE_SOCK").is_some_and(|s| !s.is_empty()) || std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|s| Path::new(&s).is_absolute())),
        "Start otalk from the Olo desktop."
    );
    let (tx, rx) = mpsc::sync_channel(1);
    let watch = olo_watch::watch([socket], move |_| {
        let _ = tx.try_send(());
    });
    let connect = || olo_rex_manage::choose_otalk_agent(request.clone(), cancel).map_err(anyhow::Error::msg);
    if connect()? {
        return Ok(());
    }
    cancelled(cancel)?;
    let program = olo_xdg::find_program("olo-rex").filter(|path| path.is_absolute()).context("Install Olo Rex Client to choose an agent.")?;
    launch(Command::new(program)).context("Couldn’t start Olo Rex Client.")?;
    let until = Instant::now() + Duration::from_secs(8);
    // Rex renames the listening socket into place. Only a missing
    // listener is safe to retry. Never replay a request after a timeout.
    loop {
        if connect()? {
            return Ok(());
        }
        loop {
            cancelled(cancel)?;
            let left = until.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "Olo Rex Client hasn’t started. Your request is saved. Open Rex and try again.");
            if watch.is_none() {
                std::thread::sleep(left.min(Duration::from_millis(100)));
                break;
            }
            if rx.recv_timeout(left.min(Duration::from_millis(100))).is_ok() {
                break;
            }
        }
    }
}

pub fn change(profile: &Profile, app: &str, ask: &ChangeRequest, cancel: &AtomicBool) -> Result<()> {
    cancelled(cancel)?;
    let state = profile.registry().status(app)?;
    ensure!(state.installed && state.enabled && state.revision == ask.base, "The app changed. Ask again.");
    choose(change_request(profile, &state.name, app, ask)?, cancel)
}

pub fn new_app(profile: &Profile, stage: &Stage, cancel: &AtomicBool) -> Result<()> {
    cancelled(cancel)?;
    let _lock = stage.lock_for_agent(profile)?;
    let request = app_request(stage)?;
    ensure!(crate::new_app::load(profile, &stage.id)? == *stage, "Reopen the current draft.");
    choose(request, cancel)
}

fn launch(mut program: Command) -> Result<()> {
    let child = program.env_remove("OLO_RESTORE").env_remove("OLO_RESTARTED").stdin(Stdio::null()).stdout(Stdio::null()).spawn()?;
    olo_xdg::reap_child(child);
    Ok(())
}

fn otalk(profile: &Profile, args: &[&str]) -> Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("--profile").arg(&profile.root).args(args);
    launch(command)
}

pub fn open_new(profile: &Profile) -> Result<()> {
    otalk(profile, &["new-app"])
}

pub fn open_app(profile: &Profile, app: &str) -> Result<()> {
    otalk(profile, &["open", app])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn a_change_names_the_exact_question_and_never_copies_records() {
        let d = tempfile::tempdir().unwrap();
        let p = Profile::new(Some(&d.path().join("Ben's profile"))).unwrap();
        fs::write(p.records().unwrap().join("private"), "a private note").unwrap();
        let mut ask = ChangeRequest { id: "question-7".into(), base: "revision-12".into(), rule: Some("total".into()), text: "Add a week total".into() };
        let a = change_request(&p, "Hours", "hours", &ask).unwrap();
        assert_eq!(a, change_request(&p, "Hours", "hours", &ask).unwrap());
        assert_ne!(a.folder, p.root);
        for token in ["Ben'\\''s profile", "Hours", "hours", "total", "revision-12", "question-7", "reply", "Add a week total"] {
            assert!(a.prompt.contains(token));
        }
        assert!(!a.prompt.contains("a private note"));
        for root in [".claude", ".agents"] {
            assert_eq!(fs::read(a.folder.join(root).join("skills/otalk/SKILL.md")).unwrap(), SKILL);
        }
        ask.text = "a\tb".into();
        assert!(change_request(&p, "Hours", "hours", &ask).unwrap().prompt.contains("a    b"));
        ask.text = "prompt\u{1b}[200~".into();
        assert!(change_request(&p, "Hours", "hours", &ask).is_err());
    }

    #[test]
    fn a_new_app_uses_only_its_staging_profile() {
        let d = tempfile::tempdir().unwrap();
        let p = Profile::new(Some(&d.path().join("private-data"))).unwrap();
        let stage = crate::new_app::create(&p, "Booklets", "Count by five").unwrap();
        let a = app_request(&stage).unwrap();
        assert_eq!(a.folder, stage.root);
        assert!(!a.prompt.contains("private-data"));
        for token in ["preview-app", "submit-app", "Count by five", &stage.id] {
            assert!(a.prompt.contains(token));
        }
        assert!(new_app(&p, &stage, &AtomicBool::new(true)).is_err());
        let old = stage.root.join(".agents/skills/otalk/SKILL.md");
        fs::write(&old, "Previous skill").unwrap();
        let updated = app_request(&stage).unwrap();
        assert_ne!(updated.prompt, a.prompt);
        assert!(updated.prompt.contains(".otalk-skill-"));
        assert_eq!(fs::read_to_string(&old).unwrap(), "Previous skill");
    }

    #[test]
    fn a_retired_or_replaced_stage_never_reaches_skill_setup() {
        let dir = tempfile::tempdir().unwrap();
        let p = Profile::new(Some(&dir.path().join("owner"))).unwrap();
        let stage = crate::new_app::create(&p, "Booklets", "Count by five").unwrap();
        let moved = dir.path().join("before");
        fs::rename(&stage.root, &moved).unwrap();
        assert!(stage.lock_for_agent(&p).is_err());
        assert!(!stage.root.exists());
        profile::private(&stage.root).unwrap();
        assert!(stage.lock_for_agent(&p).is_err());
        assert!(!stage.root.join(".agents").exists());
        fs::remove_dir(&stage.root).unwrap();
        fs::rename(moved, &stage.root).unwrap();
        let held = stage.lock_for_agent(&p).unwrap();
        assert!(crate::new_app::discard(&p, &stage.id).is_err());
        drop(held);
        crate::new_app::discard(&p, &stage.id).unwrap();
        assert!(stage.lock_for_agent(&p).is_err());
    }

    #[test]
    fn leave_user_files_and_symlinks_alone() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("work");
        let file = skill(&folder).unwrap();
        fs::write(&file, "user notes").unwrap();
        assert!(skill(&folder).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "user notes");
        fs::remove_file(&file).unwrap();
        symlink(d.path().join("missing"), &file).unwrap();
        assert!(skill(&folder).is_err());
        assert!(!d.path().join("missing").exists());
    }
}
