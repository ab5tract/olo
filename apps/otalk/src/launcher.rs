//! Only an explicit request adds an app to Deskbar. Each profile gets
//! its own entry. Open With can offer it without rewriting mimeapps.list.

use crate::{
    broker,
    profile::{self, Profile},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

pub fn instance(profile: &Profile, id: &str, safe: bool, private: bool) -> String {
    // Keep the kit's single-instance socket short even for generated IDs.
    let digest = blake3::hash(format!("{}:{id}:{safe}:{private}", profile.key).as_bytes());
    format!("olo.otalk.{}", &digest.to_hex()[..24])
}

fn path(key: &str) -> Result<PathBuf> {
    let home = olo_xdg::user_data_home().context("Set HOME or XDG_DATA_HOME before registering an app.")?;
    Ok(home.join("applications").join(format!("{key}.desktop")))
}

fn quoted(path: &Path) -> Result<String> {
    let s = path.to_str().context("Use a UTF-8 path for the otalk launcher.")?;
    ensure!(
        path.is_absolute() && !s.contains(['%', '\\', '"', '$', '`']) && !s.chars().any(char::is_control),
        "Move the host or profile to a path without control characters, double quotes, percent signs, backslashes, dollar signs or backticks."
    );
    Ok(format!("\"{s}\""))
}

fn entry(p: &Profile, id: &str, key: &str) -> Result<String> {
    let draft = broker::load(p, id, false)?;
    let m = &draft.base.manifest;
    let program = otalk_tools::compile(&p.registry(), &draft)?;
    let files = m.operations.iter().any(|op| op == "open") && program.ons.iter().any(|on| on.event.as_ref() == "open_file");
    let (code, mime) = if files { (" %f", "MimeType=text/plain;text/markdown;\n") } else { ("", "") };
    let name = &m.name;
    ensure!(!name.chars().any(char::is_control), "Remove control characters from the app name.");
    let icon = if m.icon.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) { &m.icon } else { "application" };
    let exe = quoted(&std::env::current_exe()?)?;
    let root = quoted(&p.root)?;
    let body = format!(
        "[Desktop Entry]\nType=Application\nName={name}\nGenericName=otalk ({id})\nIcon={icon}\nExec={exe} --profile {root} open {id}{code}\nTerminal=false\nCategories=Utility;\nStartupWMClass={key}\n{mime}X-Olo-Otalk={key}\n"
    );
    Ok(format!("{body}X-Olo-Otalk-Digest={}\n", blake3::hash(body.as_bytes())))
}

/// A person may have edited the generated launcher or replaced it with a
/// different one. In either case leave the file in place.
fn previous(path: &Path, key: &str) -> Result<Option<String>> {
    match path.symlink_metadata() {
        Ok(info) => ensure!(info.is_file(), "Another entry occupies {}.", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let text = String::from_utf8(profile::read(path, olo_xdg::desktop_entry::LARGEST)?)?;
    if let Some((body, digest)) = text.rsplit_once("X-Olo-Otalk-Digest=")
        && body.ends_with(&format!("X-Olo-Otalk={key}\n"))
        && digest == format!("{}\n", blake3::hash(body.as_bytes()))
    {
        return Ok(Some(text));
    }
    bail!("Another launcher or a manual change occupies {}. Move it before changing registration.", path.display())
}

pub fn register(p: &Profile, id: &str, add: bool) -> Result<Value> {
    p.registry().active_path(id)?;
    let guard = p.lock(&format!("launcher-{id}"))?;
    guard.lock()?;
    let key = instance(p, id, false, false);
    let path = path(&key)?;
    let old = previous(&path, &key)?;
    let dir = path.parent().unwrap();
    if add {
        let text = entry(p, id, &key)?;
        if old.is_none() {
            fs::create_dir_all(dir)?;
            profile::export(&path, text.as_bytes())?;
        } else if old.as_deref() != Some(&text) {
            olo_kit::store::write_private(&path, text.as_bytes())?;
            fs::File::open(dir)?.sync_all()?;
        }
    } else if old.is_some() {
        fs::remove_file(&path)?;
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(json!({"app":id,"desktop":key,"registered":add,"path":path}))
}

pub fn deactivate(p: &Profile, id: &str, remove: bool) -> Result<Value> {
    p.registry().active_path(id)?;
    let guard = p.lock(&format!("launcher-{id}"))?;
    guard.lock()?;
    let key = instance(p, id, false, false);
    let target = path(&key)?;
    let exists = previous(&target, &key)?.is_some();
    let state = broker::Broker::acquire(p)?.deactivate(id, remove)?;
    if exists {
        fs::remove_file(&target).context("The app is disabled. Run unregister to finish removing its launcher.")?;
        fs::File::open(target.parent().unwrap())?.sync_all()?;
    }
    Ok(state)
}

/// Give the caller an export plan before removal. Exclude personal
/// values and unfinished source from the response.
pub fn removal(p: &Profile, id: &str) -> Result<Value> {
    let registry = p.registry();
    let current = registry.status(id)?;
    ensure!(current.installed, "{id} is already removed.");
    let consumers = registry.consumers(id)?;
    let mut exports = vec![json!(["export", id, format!("{id}.otpack")])];
    for layer in current.layer_sha256.keys() {
        exports.push(json!(["export-layer", id, layer, format!("{id}-{layer}.otpack")]));
    }
    exports.push(json!(["backup", "shared-records.json"]));
    Ok(json!({
        "app": id, "revision": current.revision, "can_remove": consumers.is_empty(), "consumers": consumers,
        "remove": ["launcher", "installation"],
        "keep": ["published source", "personal layers", "settings", "private values", "drafts", "shared records", "history"],
        "exports": exports, "profile": p.root,
        "backup": "Close all windows and copy the profile to keep private values, settings and unsaved work.",
    }))
}
