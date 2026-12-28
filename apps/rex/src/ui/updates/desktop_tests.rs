//! A private supervisor publishes ordinary desktop records in a scratch
//! directory. Nothing here contacts a session or starts an installer.

use super::*;

const DISPLAY: &str = "fixture";
const CHOICE: &str = "upgrade-choice-fixture";
const SOURCE: &str = "upgrade-fixture.source.json";
const OFFER: &str = "upgrade-fixture.json";
const HEARD: &str = "upgrade-releases-fixture.json";

fn publish(dir: &Path, name: &str, value: Value) {
    updates::write_atomic(&dir.join(name), &serde_json::to_vec(&value).unwrap()).unwrap();
}

fn source(dir: &Path, selected: Source) -> SourceState {
    let source =
        SourceState { generation: "one".into(), installation: "fixture".into(), version: Some("2026.12.11".into()), repositories: true, folders: true, selected: Some(selected), ..Default::default() };
    publish(dir, SOURCE, json!(source));
    source
}

fn release(source: &SourceState) -> Value {
    json!({
        "generation":source.generation, "selected":source.selected, "programs":[],
        "release":{"version":"2026.12.14", "tag":"v2026.12.14", "checksum":"a".repeat(64), "summary":"private release notes"}
    })
}

fn status(dir: &Path) -> Status {
    Status::read(dir, DISPLAY).unwrap()
}

#[test]
fn deferred_review_pins_the_source_tag_and_checksum_even_when_the_version_matches() {
    let home = crate::test_dir::new("update-offer-");
    let dir = home.path();
    let from = source(dir, Source::official());
    let first = release(&from);
    publish(dir, OFFER, first.clone());
    let before = status(dir);
    assert!(before.same_offer(&status(dir)));
    for (key, replacement) in [("tag", "v2026.12.14.2".to_owned()), ("checksum", "b".repeat(64))] {
        let mut changed = first.clone();
        changed["release"][key] = replacement.into();
        publish(dir, OFFER, changed);
        let current = status(dir);
        assert!(current.available && current.offered == before.offered);
        assert!(!before.same_offer(&current));
    }
    let mut missing = first.clone();
    missing["release"]["checksum"] = Value::Null;
    publish(dir, OFFER, missing);
    assert!(!status(dir).same_offer(&status(dir)));
    let mut other = first;
    other["release"]["repo"] = "other/desktop".into();
    publish(dir, OFFER, other);
    assert!(!status(dir).available);
    assert!(!dir.join(CHOICE).exists());
}

#[test]
fn update_status_keeps_desktop_sources_separate_from_rex_channels() {
    let home = crate::test_dir::new("update-source-");
    let dir = home.path();
    let from = source(dir, Source::official());
    let mut offer = release(&from);
    publish(dir, OFFER, offer.clone());
    let report = status(dir).report();
    assert_eq!(report["scope"], "desktop");
    assert_eq!(report["source"], "official");
    assert_eq!(report["channel"], "stable");
    assert_eq!(report["automation"], "notify");
    assert_eq!(report["approval_required"], true);
    assert_eq!(report["channel_editable"], false);
    assert_eq!(report["automation_editable"], false);
    assert!(!report.to_string().contains("private"));
    assert!(!report.to_string().contains(&"a".repeat(64)));
    for phase in ["downloading", "unpacking", "installing"] {
        offer["installing"] = json!({"doing":phase,"fraction":0.25});
        publish(dir, OFFER, offer.clone());
        let report = status(dir).report();
        assert_eq!(report["phase"], phase);
        assert_eq!(report["progress"], 0.25);
        assert_eq!(report["available"], false);
    }
    offer["installing"] = json!({"doing":"private server text","fraction":2});
    publish(dir, OFFER, offer);
    let report = status(dir).report();
    assert_eq!(report["phase"], "installing");
    assert!(report["progress"].is_null());
    assert!(!report.to_string().contains("private"));
    source(dir, Source::Repository("private/fork".into()));
    let report = status(dir).report();
    assert_eq!(report["source"], "repository");
    assert!(report["channel"].is_null());
    assert!(!report.to_string().contains("private"));
    source(dir, Source::Folder(dir.join("private")));
    let report = status(dir).report();
    assert_eq!(report["source"], "build");
    assert!(report["channel"].is_null() && report["automation"].is_null());
    assert!(!report.to_string().contains("private"));
    assert!(!dir.join(CHOICE).exists());
}

#[test]
fn a_private_check_publishes_only_check_and_preserves_a_pending_choice() {
    let home = crate::test_dir::new("update-check-");
    let dir = home.path();
    let from = source(dir, Source::official());
    let choice = dir.join(CHOICE);
    std::fs::write(&choice, "build").unwrap();
    assert!(request_check(dir, DISPLAY, status(dir), Duration::ZERO, || panic!("signalled over an existing choice")).is_err());
    assert_eq!(std::fs::read_to_string(&choice).unwrap(), "build");
    std::fs::remove_file(&choice).unwrap();
    let checked = request_check(dir, DISPLAY, status(dir), Duration::from_secs(3), || {
        assert_eq!(std::fs::read_to_string(&choice).unwrap(), "check");
        std::fs::remove_file(&choice).unwrap();
        publish(dir, HEARD, json!({"at":100,"newer":true,"version":"2026.12.14"}));
        publish(dir, OFFER, release(&from));
        Ok(())
    })
    .unwrap();
    assert!(checked.available);
    assert_eq!(checked.checked, Some(100));
    assert!(!choice.exists());
    assert!(!std::fs::read_dir(dir).unwrap().flatten().any(|f| f.file_name().as_encoded_bytes().starts_with(b"rex-check-")));
}

#[test]
fn a_source_change_or_silent_supervisor_never_counts_as_a_successful_check() {
    let home = crate::test_dir::new("update-check-late-");
    let dir = home.path();
    let original = source(dir, Source::official());
    let consume = || {
        let choice = dir.join(CHOICE);
        assert_eq!(std::fs::read_to_string(&choice).unwrap(), "check");
        std::fs::remove_file(choice).unwrap();
    };
    let silent = request_check(dir, DISPLAY, status(dir), Duration::ZERO, || {
        consume();
        Ok(())
    });
    assert_eq!(silent.err().as_deref(), Some("Software Update hasn’t reported a result yet."));
    let switched = request_check(dir, DISPLAY, status(dir), Duration::from_secs(3), || {
        consume();
        publish(dir, SOURCE, json!(SourceState { generation: "two".into(), ..original }));
        Ok(())
    });
    assert_eq!(switched.err().as_deref(), Some("The update source changed. Check again."));
    assert!(!dir.join(CHOICE).exists());
}
