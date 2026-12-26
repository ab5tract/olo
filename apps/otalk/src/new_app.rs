//! Rex edits source in its own private profile. Only the New App window
//! can publish the package that the person reviewed.

use std::{
    collections::BTreeSet,
    fmt::Write,
    fs::{self, File},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

use anyhow::{Context, Result, bail, ensure};
use otalk_check::{Fixture, Options, Preview, Report, Runner, StopFlag};
use otalk_lang::Program;
use otalk_package::{Package, Proof, Registry};
use otalk_store::apps::preflight::Plan;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::profile::{self, Profile};

const VERSION: u32 = 1;
const REQUEST: &str = "request.json";
const READY: &str = "ready.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Stage {
    pub id: String,
    pub root: PathBuf,
    pub name: String,
    #[serde(skip)]
    pub text: String,
}

impl Stage {
    /// Hold the same lock as discard while preparing the handoff. A
    /// window can outlive the request or its original folder.
    pub fn lock_for_agent(&self, profile: &Profile) -> Result<File> {
        let lock = exclusive(&self.root)?;
        ensure!(load(profile, &self.id)? == *self, "This request changed. Reopen the current draft.");
        Ok(lock)
    }

    pub fn submission(&self) -> PathBuf {
        self.root.join(READY)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Review {
    pub name: String,
    pub app: String,
    pub digest: String,
    pub summary: String,
    pub sha256: String,
    pub access: Vec<String>,
    pub checks: Report,
    pub preview: Preview,
    pub grants: Vec<String>,
    pub synthetic: bool,
    pub installed: bool,
}

// The editor gets a copy of this request. Keep the original with the owner
// so a renamed or replaced directory cannot answer another request.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    id: String,
    name: String,
    text: String,
    created: i64,
    device: u64,
    inode: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    version: u32,
    id: String,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reservation {
    digest: String,
    revision: String,
}

fn running(cancel: &StopFlag) -> Result<()> {
    ensure!(!cancel.load(Ordering::Acquire), "The new app request was cancelled.");
    Ok(())
}

fn hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid(id: &str) -> Result<()> {
    ensure!(id.strip_prefix("app-").is_some_and(|s| hex(s, 32)), "Choose a pending New App request.");
    Ok(())
}

fn directory(path: &Path) -> Result<File> {
    let file = File::options().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path)?;
    let meta = file.metadata()?;
    // SAFETY: geteuid takes no arguments.
    ensure!(meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0, "The New App folder must be private and owned by you.");
    Ok(file)
}

fn projects(profile: &Profile) -> Result<PathBuf> {
    Ok(profile.root.parent().context("Choose a profile with a parent folder.")?.join(format!(".otalk-new-{}", profile.key)))
}

fn index(profile: &Profile) -> PathBuf {
    profile.root.join(".new-apps")
}

fn ticket(profile: &Profile, id: &str) -> Result<PathBuf> {
    valid(id)?;
    let dir = index(profile);
    directory(&dir)?;
    Ok(dir.join(format!("{id}.json")))
}

fn request(root: &Path, id: &str) -> Result<Request> {
    valid(id)?;
    ensure!(root.file_name().is_some_and(|name| name == id), "Use the staging profile for this request.");
    let meta = directory(root)?.metadata()?;
    let item: Request = serde_json::from_slice(&profile::read(&root.join(REQUEST), 128 * 1024)?)?;
    ensure!(item.version == VERSION && item.id == id && (item.device, item.inode) == (meta.dev(), meta.ino()), "The staging profile changed. Start a new request.");
    Ok(item)
}

pub fn create(profile: &Profile, name: &str, text: &str) -> Result<Stage> {
    let name = name.trim();
    let text = text.trim();
    ensure!(!text.is_empty() && text.len() <= 16 * 1024, "Describe the app in up to 16 KiB.");
    let package = otalk_tools::create(name, "local")?;
    let id = package.manifest.id.clone();
    let jobs = projects(profile)?;
    profile::private(&jobs)?;
    profile::private(&index(profile))?;
    let root = jobs.join(&id);
    fs::DirBuilder::new().mode(0o700).create(&root)?;
    let meta = directory(&root)?.metadata()?;
    let source = root.join("source");
    package.write_dir(&source)?;
    fs::set_permissions(&source, fs::Permissions::from_mode(0o700))?;
    let item = Request { version: VERSION, id: id.clone(), name: name.into(), text: text.into(), created: profile::now(), device: meta.dev(), inode: meta.ino() };
    let bytes = serde_json::to_vec(&item)?;
    profile::export(&root.join(REQUEST), &bytes)?;
    File::open(jobs)?.sync_all()?;
    // Publish the owner's index entry only after the starter is complete.
    profile::export(&ticket(profile, &id)?, &bytes)?;
    Ok(Stage { id, root, name: item.name, text: item.text })
}

fn pending(profile: &Profile, id: &str) -> Result<(i64, Stage)> {
    let path = ticket(profile, id)?;
    ensure!(!profile.registry().active_path(id)?.try_exists()?, "This app ID already has an installation history.");
    let item: Request = serde_json::from_slice(&profile::read(&path, 128 * 1024)?)?;
    let parent = projects(profile)?;
    directory(&parent)?;
    let root = parent.join(id);
    ensure!(item == request(&root, id)?, "The request changed. Start a new request.");
    Ok((item.created, Stage { id: item.id, root, name: item.name, text: item.text }))
}

pub fn load(profile: &Profile, id: &str) -> Result<Stage> {
    Ok(pending(profile, id)?.1)
}

pub fn list(profile: &Profile) -> Result<Vec<Stage>> {
    let dir = index(profile);
    if !dir.try_exists()? {
        return Ok(Vec::new());
    }
    directory(&dir)?;
    let mut stages = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".json")) else { continue };
        // A missing or replaced workspace must not hide the other proposals.
        if entry.file_type()?.is_file()
            && let Ok(stage) = pending(profile, id)
        {
            stages.push(stage);
        }
    }
    stages.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    Ok(stages.into_iter().map(|(_, stage)| stage).collect())
}

fn exclusive(root: &Path) -> Result<File> {
    let lock = directory(root)?;
    lock.try_lock().context("Another operation is using this request. Try again.")?;
    Ok(lock)
}

/// Retire this request. Keep the source and any other files the editor
/// created so discarding a proposal can never erase unrelated work.
pub fn discard(profile: &Profile, id: &str) -> Result<()> {
    let stage = load(profile, id)?;
    let lock = exclusive(&stage.root)?;
    load(profile, id)?;
    fs::remove_file(ticket(profile, id)?)?;
    File::open(index(profile))?.sync_all()?;
    fs::remove_file(format!("/proc/self/fd/{}/{REQUEST}", lock.as_raw_fd()))?;
    lock.sync_all()?;
    Ok(())
}

fn source(root: &Path, id: &str, name: &str) -> Result<Package> {
    // Keep the directory open while the package reader pins each child.
    // Files next to source/, including the agent's skills, stay outside it.
    let dir = directory(&root.join("source"))?;
    let package = Package::open(format!("/proc/self/fd/{}", dir.as_raw_fd()))?;
    let m = &package.manifest;
    ensure!(m.id == id && m.name == name && m.publisher == "local" && m.version == 1, "Keep the starter’s ID, name, publisher and version in manifest.json.");
    ensure!(m.dependencies.is_empty(), "Build a standalone app. The staging profile has no other apps.");
    Ok(package)
}

const FILES: &str = "Read and write chosen files";

fn access(package: &Package, program: &Program) -> Result<Vec<String>> {
    // Use the compiler's source spans. One declaration can cover several
    // verbs, and a module can add a declaration outside app.otalk.
    let mut requests = BTreeSet::new();
    for need in &program.needs {
        let words = need.at.of(&program.source).split_whitespace().skip(1).take_while(|word| *word != "because");
        requests.insert(words.collect::<Vec<_>>().join(" "));
    }
    if ["choose_files", "choose_place", "read_text", "save_text"].iter().any(|key| program.calls(key)) {
        requests.insert(FILES.to_owned());
    }
    let listed = package.manifest.access.iter().cloned().collect::<BTreeSet<_>>();
    ensure!(listed == requests, "Set access in manifest.json to {} to match the app.", serde_json::to_string(&requests)?);
    Ok(requests.into_iter().collect())
}

struct Checked {
    program: Arc<Program>,
    access: Vec<String>,
    checks: Report,
    preview: Preview,
}

fn check(package: &Package, cancel: &StopFlag) -> Result<Checked> {
    running(cancel)?;
    // A fresh registry has no installed predecessor, personal layers,
    // permissions or data owner. Each check gets its own synthetic store.
    let temp = tempfile::Builder::new().permissions(fs::Permissions::from_mode(0o700)).tempdir_in("/var/tmp")?;
    let registry = Registry::new(temp.path());
    let draft = registry.propose(package.clone())?;
    let mut fixture = Fixture::default();
    let (program, dependencies) = otalk_tools::prepare_trial(&registry, &draft, &mut fixture)?;
    let access = access(package, &program)?;
    running(cancel)?;
    let options = Options { rerun: true, cancel: cancel.clone(), kit_api: otalk_package::HOST, settings: fixture.settings.clone(), ..Default::default() };
    let checks = Runner::default().run(program.clone(), &options);
    running(cancel)?;
    if let Some(issue) = &checks.issue {
        bail!("{issue}");
    }
    if let Some(failed) = checks.evidence.iter().find(|e| e.status != otalk_check::Status::Passed) {
        bail!("Check “{}” failed. {}", failed.name, failed.actual.as_deref().unwrap_or("Review checks.otalk."));
    }
    ensure!(checks.passed(), "Add an executable example to checks.otalk.");
    let preview = otalk_check::preview_with(program.clone(), &fixture, &[], &dependencies, cancel.clone())?;
    ensure!(!preview.view.nodes.is_empty(), "Give the app a visible first screen.");
    running(cancel)?;
    Ok(Checked { program, access, checks, preview })
}

fn archive(root: &Path, sha256: &str) -> Result<PathBuf> {
    ensure!(hex(sha256, 64), "Invalid package digest.");
    Ok(root.join(format!("{sha256}.otpack")))
}

fn verify_archive(root: &Path, sha256: &str) -> Result<()> {
    let bytes = profile::read(&archive(root, sha256)?, otalk_package::MAX_ARCHIVE as u64)?;
    let info = otalk_package::inspect_bytes(&bytes)?;
    ensure!(info.kind == "app" && info.sha256 == sha256, "The submitted package changed. Submit the source again.");
    Ok(())
}

fn prepare(profile: &Profile, id: &str, submit: bool) -> Result<Value> {
    let root = &profile.root;
    let _lock = exclusive(root)?;
    let item = request(root, id)?;
    let package = source(root, id, &item.name)?;
    let sha256 = package.inspect()?.sha256;
    let checked = check(&package, &StopFlag::default())?;
    if submit {
        let path = archive(root, &sha256)?;
        if !path.try_exists()? {
            package.pack(&path)?;
        }
        verify_archive(root, &sha256)?;
        ensure!(request(root, id)? == item && source(root, id, &item.name)? == package, "The source changed during checks. Submit the current version.");
        // A retry can reuse the same archive. Only this final rename wakes
        // the window, after both the package and the checks are complete.
        let ready = Submission { version: VERSION, id: id.to_owned(), sha256: sha256.clone() };
        profile::replace(&root.join(READY), &serde_json::to_vec(&ready)?)?;
    }
    Ok(json!({"version":VERSION, "ok":true, "id":id, "app":id, "name":item.name, "sha256":sha256,
        "submitted":submit, "installed":false, "synthetic":true, "grants":[], "access":checked.access, "preview":checked.preview, "checks":checked.checks}))
}

pub fn preview(profile: &Profile, id: &str) -> Result<Value> {
    prepare(profile, id, false)
}

pub fn submit(profile: &Profile, id: &str) -> Result<Value> {
    prepare(profile, id, true)
}

fn submitted(profile: &Profile, id: &str) -> Result<Option<(Package, String)>> {
    let stage = load(profile, id)?;
    let path = stage.submission();
    if !path.try_exists()? {
        return Ok(None);
    }
    let ready: Submission = serde_json::from_slice(&profile::read(&path, 1024)?)?;
    ensure!(ready.version == VERSION && ready.id == id, "The submission belongs to another request.");
    verify_archive(&stage.root, &ready.sha256)?;
    let package = source(&stage.root, id, &stage.name)?;
    ensure!(package.inspect()?.sha256 == ready.sha256, "The source changed after submission. Submit it again.");
    Ok(Some((package, ready.sha256)))
}

// Resolve only the schema. No record values or grants enter the stage.
fn plan(profile: &Profile, sha256: &str, package: &Package, program: &Arc<Program>) -> Result<(Plan, String)> {
    let folder = profile.root.join(".records");
    if folder.try_exists()? {
        directory(&folder)?;
    }
    let plan = otalk_store::Store::match_kinds(&folder, &package.manifest.id, false, program.clone())?;
    let bytes = serde_json::to_vec(&(VERSION, &profile.key, otalk_package::HOST, otalk_lang::COMPILER_VERSION, sha256, &plan.kinds, &plan.permissions))?;
    Ok((plan, blake3::hash(&bytes).to_hex().to_string()))
}

fn one_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn summary(package: &Package, checked: &Checked, plan: &Plan) -> Result<String> {
    let count = checked.checks.evidence.len();
    let noun = if count == 1 { "check" } else { "checks" };
    let mut text = format!("{count} {noun} passed on example data. Installation grants no access.\n");
    if !plan.permissions.is_empty() || !checked.access.is_empty() {
        text.push_str("\nRequested access\n");
        for (need, (operation, fields)) in checked.program.needs.iter().zip(&plan.permissions) {
            text.push_str(operation);
            if !fields.is_empty() {
                write!(text, " ({})", fields.iter().map(String::as_str).collect::<Vec<_>>().join(", "))?;
            }
            writeln!(text, "    “{}”", one_line(&need.because))?;
        }
        if checked.access.iter().any(|s| s == FILES) {
            writeln!(text, "{FILES}")?;
        }
    }
    if !package.manifest.operations.is_empty() {
        writeln!(text, "\nPublished operations\n{}", package.manifest.operations.join(", "))?;
    }
    if !plan.kinds.is_empty() {
        text.push_str("\nCollections\n");
        for (kind, resolved) in &plan.kinds {
            writeln!(text, "{kind}    {} ({})", resolved.collection, resolved.resolution)?;
        }
    }
    ensure!(text.len() <= 8192, "The access list is too long to review in New App. Reduce the number of requests.");
    let mut controls = otalk_kit::preview_controls(&checked.preview.view).peekable();
    if controls.peek().is_some() {
        text.push_str("First screen\n");
    }
    for (kind, name, words) in controls.take(8) {
        let label = one_line(name);
        let value = one_line(&words);
        let words = if value.is_empty() || value == label {
            format!("{kind}    {label}")
        } else if label.is_empty() {
            format!("{kind}    {value}")
        } else {
            format!("{label}    {value}")
        };
        writeln!(text, "{}", &words[..words.floor_char_boundary(160)])?;
    }
    text.push_str("\nChecks\n");
    for example in checked.checks.evidence.iter().take(8) {
        let name = one_line(&example.name);
        writeln!(text, "Passed    {}", &name[..name.floor_char_boundary(160)])?;
    }
    if checked.checks.evidence.len() > 8 {
        writeln!(text, "{} more passed.", checked.checks.evidence.len() - 8)?;
    }
    if !checked.preview.effects.is_empty() {
        writeln!(text, "\nSimulated opening actions    {}", checked.preview.effects.len())?;
    }
    Ok(text)
}

pub fn review(profile: &Profile, id: &str) -> Result<Option<Review>> {
    review_with_cancel(profile, id, StopFlag::default())
}

pub fn review_with_cancel(profile: &Profile, id: &str, cancel: StopFlag) -> Result<Option<Review>> {
    running(&cancel)?;
    let Some((package, sha256)) = submitted(profile, id)? else { return Ok(None) };
    // Treat the marker as a notification. Recompute all evidence here.
    let checked = check(&package, &cancel)?;
    let (plan, digest) = plan(profile, &sha256, &package, &checked.program)?;
    let summary = summary(&package, &checked, &plan)?;
    ensure!(submitted(profile, id)?.is_some_and(|(_, sha)| sha == sha256), "The agent submitted a newer package. Review it again.");
    running(&cancel)?;
    Ok(Some(Review {
        name: package.manifest.name,
        app: id.to_owned(),
        digest,
        summary,
        sha256,
        access: checked.access,
        checks: checked.checks,
        preview: checked.preview,
        grants: vec![],
        synthetic: true,
        installed: false,
    }))
}

#[cfg(test)]
fn install(profile: &Profile, id: &str, digest: &str) -> Result<String> {
    install_with_cancel(profile, id, digest, StopFlag::default())
}

/// Only the owner's confirmation supplies the review digest. Recheck both
/// the source and the local mapping before publishing the first receipt.
pub fn install_with_cancel(profile: &Profile, id: &str, digest: &str, cancel: StopFlag) -> Result<String> {
    running(&cancel)?;
    let registry = profile.registry();
    let reservation = ticket(profile, id)?.with_extension("installation");
    let _lock = exclusive(&projects(profile)?.join(id))?;
    if registry.active_path(id)?.try_exists()? {
        // A crash after active.json changed can lose the original reply.
        let prior: Reservation = serde_json::from_slice(&profile::read(&reservation, 1024).context("This app ID already has an installation history.")?)?;
        let live = registry.status(id)?;
        ensure!(live.installed && live.enabled && prior.digest == digest && prior.revision == live.revision, "This app has changed since installation.");
        return Ok(live.id);
    }
    let (package, sha256) = submitted(profile, id)?.context("Wait for the agent to submit a checked app.")?;
    let checked = check(&package, &cancel)?;
    let verify = |package: &Package| -> Result<()> {
        let (_, current) = plan(profile, &sha256, package, &checked.program)?;
        ensure!(current == digest, "The package or its access changed. Review the current proposal.");
        running(&cancel)
    };
    verify(&package)?;
    let draft = registry.propose(package)?;
    ensure!(draft.expected.is_none(), "A different installation claimed this app ID.");
    let candidate = registry.prepare_with_inputs(&draft, "new app", |effective, _| {
        ensure!(effective.base_sha256 == sha256, "The approved source changed.");
        // The registry has now recorded the schema version it will compare
        // again under the publication lock.
        verify(&draft.base)?;
        Ok(Proof::new(&checked.program))
    })?;
    let reserve = || -> Result<()> {
        ensure!(submitted(profile, id)?.is_some_and(|(_, sha)| sha == sha256), "The submission changed. Review the new package.");
        let decision = Reservation { digest: digest.into(), revision: candidate.receipt().revision.clone() };
        profile::replace(&reservation, &serde_json::to_vec(&decision)?)?;
        running(&cancel)
    };
    if let Err(error) = reserve() {
        let _ = registry.cancel(&candidate);
        return Err(error);
    }
    Ok(registry.commit(&candidate, candidate.inputs())?.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn setup() -> Result<(tempfile::TempDir, Profile, Stage, Profile)> {
        let home = tempfile::tempdir_in("/var/tmp")?;
        let owner = Profile::new(Some(&home.path().join("owner")))?;
        let stage = create(&owner, "Booklets", "Count a bundle of five.")?;
        let editor = Profile::new(Some(&stage.root))?;
        Ok((home, owner, stage, editor))
    }

    fn update(stage: &Stage, path: &str, old: &str, new: &str) -> Result<()> {
        let path = stage.root.join("source").join(path);
        let text = fs::read_to_string(&path)?;
        ensure!(text.contains(old), "Missing starter text.");
        Ok(fs::write(&path, text.replace(old, new))?)
    }

    #[test]
    fn a_checked_handback_installs_only_the_source_the_person_saw() -> Result<()> {
        let (_home, owner, stage, editor) = setup()?;
        let id = &stage.id;
        assert!(!editor.root.starts_with(&owner.root));
        assert_eq!(load(&owner, id)?.text, stage.text);
        assert_eq!(list(&owner)?.len(), 1);
        assert!(serde_json::to_value(list(&owner)?)?[0].get("text").is_none());
        assert!(review(&owner, id)?.is_none());
        assert!(submit(&owner, id).is_err());
        for name in [".agents/skills/otalk", ".claude/skills/otalk", ".records"] {
            let dir = stage.root.join(name);
            fs::create_dir_all(&dir)?;
            fs::write(dir.join("private"), "Only in the staging profile")?;
        }
        update(&stage, "app.otalk", "count += 1", "count += 5")?;
        assert!(submit(&editor, id).is_err());
        assert!(!stage.submission().exists());
        update(&stage, "checks.otalk", "== 1", "== 5")?;
        for path in ["app.otalk", "checks.otalk", "catalogs/en.json"] {
            update(&stage, path, "Add one", "Add five")?;
        }
        update(&stage, "spec.md", "Add one increases the count by one", "Add five increases the count by five")?;
        let example = preview(&editor, id)?;
        assert_eq!(example["submitted"], false);
        assert!(!stage.submission().exists());
        let reply = submit(&editor, id)?;
        assert_eq!(reply["installed"], false);
        assert_eq!(reply["grants"], json!([]));
        assert_eq!(reply["sha256"], submit(&editor, id)?["sha256"]);
        assert!(!reply.to_string().contains("Only in the staging profile"));
        let checked = review(&owner, id)?.unwrap();
        assert_eq!(reply["sha256"], checked.sha256);
        assert!(checked.summary.contains("Add five") && checked.checks.passed());
        assert!(checked.summary.lines().take(4).any(|line| line.contains("Add five")));
        assert!(!checked.summary.contains("Column"));
        assert!(!owner.root.join(".records").exists());
        assert!(owner.registry().list()?.is_empty());
        let installed = install(&owner, id, &checked.digest)?;
        let receipt = owner.registry().status(&installed)?;
        assert_eq!(receipt.base_sha256, checked.sha256);
        assert!(owner.registry().launch(&installed, false)?.source.contains("count += 5"));
        assert!(!owner.root.join(&installed).join(".records").exists());
        assert!(!owner.root.join(".records").exists());
        assert!(list(&owner)?.is_empty());
        assert_eq!(install(&owner, id, &checked.digest)?, installed);
        assert_eq!(owner.registry().status(id)?, receipt);
        assert!(install(&owner, id, "stale").is_err());
        assert!(discard(&owner, id).is_err());
        Ok(())
    }

    #[test]
    fn changed_source_needs_another_submission_and_review() -> Result<()> {
        let (_home, owner, stage, editor) = setup()?;
        let id = &stage.id;
        submit(&editor, id)?;
        let first = review(&owner, id)?.unwrap();
        update(&stage, "app.otalk", "Button(", "Broken(")?;
        assert!(submit(&editor, id).is_err());
        assert!(review(&owner, id).is_err());
        assert!(install(&owner, id, &first.digest).is_err());
        update(&stage, "app.otalk", "Broken(", "Button(")?;
        update(&stage, "app.otalk", "gap: 8", "gap: 12")?;
        submit(&editor, id)?;
        let latest = review(&owner, id)?.unwrap();
        assert_ne!(latest.digest, first.digest);
        assert!(install(&owner, id, &first.digest).is_err());
        let cancel = StopFlag::default();
        cancel.store(true, Ordering::Release);
        assert!(review_with_cancel(&owner, id, cancel.clone()).is_err());
        assert!(install_with_cancel(&owner, id, &latest.digest, cancel).is_err());
        fs::write(archive(&stage.root, &latest.sha256)?, b"changed")?;
        assert!(install(&owner, id, &latest.digest).is_err());
        assert!(owner.registry().list()?.is_empty());
        Ok(())
    }

    #[test]
    fn a_submission_cannot_claim_another_app_or_approve_its_own_access() -> Result<()> {
        let (_home, owner, stage, editor) = setup()?;
        let id = &stage.id;
        let other = create(&owner, "Another", "Keep this separate.")?;
        assert!(submit(&editor, &other.id).is_err());
        assert!(load(&owner, "../owner").is_err());
        update(&stage, "manifest.json", id, &other.id)?;
        assert!(submit(&editor, id).is_err());
        update(&stage, "manifest.json", &other.id, id)?;
        update(&stage, "manifest.json", "Booklets", "Fake")?;
        assert!(submit(&editor, id).is_err());
        update(&stage, "manifest.json", "Fake", "Booklets")?;
        update(&stage, "app.otalk", "state count", "needs notices because \"Announce the new count.\"\n    state count")?;
        update(&stage, "app.otalk", "count += 1", "count += 1; notify(\"Added\")")?;
        assert!(submit(&editor, id).unwrap_err().to_string().contains("manifest.json"));
        update(&stage, "manifest.json", "\"access\": []", "\"access\": [\"notices\"]")?;
        let reply = submit(&editor, id)?;
        let checked = review(&owner, id)?.unwrap();
        assert_eq!(checked.access, ["notices"]);
        assert!(checked.summary.contains("Announce the new count."));
        let fake = json!({"version":1,"id":id,"sha256":reply["sha256"],"grants":["notices"]});
        profile::replace(&stage.submission(), &serde_json::to_vec(&fake)?)?;
        assert!(review(&owner, id).is_err());
        assert!(install(&owner, id, &checked.digest).is_err());
        assert!(!owner.root.join(".records").exists());
        assert!(owner.registry().list()?.is_empty());
        Ok(())
    }

    #[test]
    fn a_local_collection_change_invalidates_review_without_sharing_rows() -> Result<()> {
        let (_home, owner, stage, editor) = setup()?;
        let id = &stage.id;
        update(&stage, "manifest.json", "\"access\": []", "\"access\": [\"Bundle read\"]")?;
        update(&stage, "app.otalk", "state count", "needs Bundle read because \"Show how many bundles exist.\"\n    state count")?;
        update(&stage, "app.otalk", "// @anchor buttons", "Text(\"{Bundle.all().count}\", name: \"Bundles\")")?;
        let main = stage.root.join("source/app.otalk");
        fs::write(&main, fs::read_to_string(&main)? + "\nkind Bundle { caption: Text }\n")?;
        submit(&editor, id)?;
        let before = review(&owner, id)?.unwrap();
        let store = otalk_store::Store::open(&owner.records()?)?;
        let code = "app Other { view { Text(\"Other\") } }\nkind Bundle { caption: Text }";
        store.bind("other", otalk_store::Parts { code: code.into(), ..Default::default() }, 1)?;
        let row = otalk_store::Edit::Add { id: "one".into(), kind: "Bundle".into(), body: json!({"caption":"Private stock"}) };
        store.edit(&[row], &otalk_store::Who::default())?;
        let after = review(&owner, id)?.unwrap();
        assert_ne!(after.digest, before.digest);
        assert!(after.summary.contains("caption"));
        assert!(!serde_json::to_string(&after)?.contains("Private stock"));
        assert_eq!(after.preview.view.walk().find(|n| n.label() == "Bundles").unwrap().text(), "0");
        assert!(install(&owner, id, &before.digest).is_err());
        assert!(owner.registry().list()?.is_empty());
        Ok(())
    }

    #[test]
    fn discard_preserves_the_work_and_refuses_a_replaced_profile() -> Result<()> {
        let (home, owner, stage, editor) = setup()?;
        let other = create(&owner, "Lists", "Save a shopping list.")?;
        let old = home.path().join("original");
        fs::rename(&stage.root, &old)?;
        symlink(&old, &stage.root)?;
        assert!(load(&owner, &stage.id).is_err());
        assert!(discard(&owner, &stage.id).is_err());
        assert_eq!(list(&owner)?.first().unwrap().id, other.id);
        fs::remove_file(&stage.root)?;
        fs::rename(&old, &stage.root)?;
        let unknown = stage.root.join("notes");
        fs::write(&unknown, "Keep my notes.")?;
        discard(&owner, &stage.id)?;
        assert!(stage.root.join("source/app.otalk").is_file());
        assert_eq!(fs::read_to_string(&unknown)?, "Keep my notes.");
        assert!(submit(&editor, &stage.id).is_err());
        discard(&owner, &other.id)?;
        assert!(list(&owner)?.is_empty());
        Ok(())
    }
}
