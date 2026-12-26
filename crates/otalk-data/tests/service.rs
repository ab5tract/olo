//! The second process runs this test executable as a separate app host.
//! No session service or user profile participates.

use anyhow::{Context, Result};
use otalk_data::{Batch, Client, Event, Service, Watch};
use otalk_lang::access::Access;
use otalk_store::{Do, Edit, Find, Is, Long, May, Parts, Scope, Store, Who};
use serde_json::json;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{process::Command, thread};

const LOG: &str = r#"app Hours {
    needs Event read, change because "Read the log and update notes"
    view { for e in Event.all() { Button(e.title, press: () => { change e { title = "edited" } }) } }
}"#;
const BILL: &str = r#"app Billing {
    needs Charge read, change because "Adjust the billable minutes"
    view {
        for c in Charge.all() { Button(c.job, press: () => { change c { minutes += 15 } }) }
    }
}
kind Charge {
    job: Text
    begins: Time
    minutes: Int
}
lens Charge from Event {
    job = place
    begins = start
    minutes = minutes(from: start, to: end) writes end
    hide title
    repeat shown one by one
}
"#;
const CHILD: &str = "OTALK_DATA_TEST_CLIENT";

fn setup(store: &Store) -> Result<()> {
    for (id, code) in [("hours", LOG), ("billing", BILL)] {
        let parts = Parts { title: id.into(), code: code.into(), ..Default::default() };
        let ready = store.bind(id, parts, 0).map_err(|e| anyhow::anyhow!("{e:?}"))?;
        for need in &ready.program.needs {
            store.grant(&ready, &need.access, Long::Always, 0)?
        }
    }
    let edits = [("monday", "Atlas", 120), ("tuesday", "Ferry", 75), ("wednesday", "Atlas", 90), ("thursday", "Ferry", 120)].map(|(id, name, minutes)| Edit::Add {
        kind: "Event".into(),
        id: id.into(),
        body: json!({"title":"owner only","place":name,"start":0,"end":minutes*60_000}),
    });
    store.edit(&edits, &Who::default())
}

fn find(kind: &str) -> Find {
    Find { kind: kind.into(), ..Default::default() }
}
fn minutes(n: i64) -> Do {
    Do::Change { kind: "Charge".into(), id: "monday".into(), fields: vec![("minutes".into(), json!(n))] }
}
fn next(mut watch: Watch) -> Result<(Watch, Batch)> {
    let cancel = watch.cancel_handle();
    let (tx, rx) = std::sync::mpsc::channel();
    let work = thread::spawn(move || {
        let _ = tx.send(watch.next_batch().map(|batch| (watch, batch)));
    });
    let result = rx.recv_timeout(Duration::from_secs(5));
    if result.is_err() {
        cancel.cancel()
    }
    work.join().unwrap();
    result.context("The query update did not arrive.")?
}

#[test]
fn two_processes_and_one_log() -> Result<()> {
    if let Some(socket) = std::env::var_os(CHILD) {
        let mut billing = Client::connect(std::path::Path::new(&socket), "billing")?;
        let rows = billing.things(&find("Charge"), 0)?;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].body["minutes"], 120);
        assert!(!serde_json::to_string(&rows)?.contains("owner only"));
        let mut hidden = find("Charge");
        hidden.filters.push(("title".into(), Is::Same, json!("owner only")));
        assert!(billing.things(&hidden, 0).is_err());
        billing.begin()?;
        billing.edit(minutes(135), None)?;
        assert_eq!(billing.commit(1, 0)?, May::Yes);
        return Ok(());
    }
    let dir = tempfile::tempdir_in("/var/tmp")?;
    let db = Store::open(dir.path())?;
    assert!(Store::open(dir.path()).is_err());
    setup(&db)?;
    let socket = dir.path().join("data");
    let service = Service::start(&db, &socket)?;
    let mut hours = Client::connect(&socket, "hours")?;
    let mut watch = hours.watch(find("Event"))?;
    let child = Command::new(std::env::current_exe()?).args(["--exact", "two_processes_and_one_log"]).env(CHILD, &socket).output()?;
    assert!(child.status.success(), "{} {}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
    // The change committed after the query opened and before its first batch was read.
    let initial = watch.next_batch()?;
    assert!(initial.initial);
    assert_eq!(initial.changes.len(), 4);
    let (watch, batch) = next(watch)?;
    assert!(!batch.initial && batch.sequence > initial.sequence);
    assert_eq!(batch.changes.len(), 1);
    let change = &batch.changes[0];
    assert_eq!(change.event, Event::Updated);
    assert_eq!(change.row.as_ref().unwrap().body["end"], 8_100_000);
    assert_eq!(hours.count(&find("Event"))?, 4);
    hours.begin()?;
    hours.edit(Do::Change { kind: "Event".into(), id: "monday".into(), fields: vec![("title".into(), json!("newer note"))] }, None)?;
    hours.commit(2, 1)?;
    db.apply_inverse(&db.plan_inverse(batch.sequence)?, 2)?;
    let monday = db.get("Event", "monday")?.unwrap();
    assert_eq!(monday["end"], 7_200_000);
    assert_eq!(monday["title"], "newer note");
    drop(watch);
    let mut recovered = hours.watch_since(find("Event"), batch.sequence)?;
    let later = recovered.next_batch()?;
    assert_eq!(later.changes.len(), 2);
    assert!(later.changes[0].revision < later.changes[1].revision);
    service.shutdown();
    let _new = Service::start(&db, &socket)?;
    hours.reconnect()?;
    assert_eq!(hours.count(&find("Event"))?, 4);
    Ok(())
}

#[test]
fn expiry_scope_revocation_and_cancel() -> Result<()> {
    let dir = tempfile::tempdir_in("/var/tmp")?;
    let db = Store::open(dir.path())?;
    setup(&db)?;
    let socket = dir.path().join("data");
    let _server = Service::start(&db, &socket)?;
    let ready = db.bound("billing")?;
    let mut app = Client::connect(&socket, "billing")?;
    let read = Access::Read("Charge".into());
    let change = Access::Change("Charge".into());
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
    db.grant(&ready, &read, Long::Quarter, now - 1_000_000)?;
    assert!(app.things(&find("Charge"), now - 999_999)?.is_empty());
    db.grant(&ready, &read, Long::Once, now)?;
    let mut passive = app.watch_all()?;
    assert!(passive.next_batch()?.changes.is_empty());
    drop(passive);
    assert_eq!(app.may(&read)?, May::Yes);
    assert_eq!(app.dispatch(&read)?, May::Yes);
    assert_eq!(app.dispatch(&read)?, May::Ask);
    db.grant(&ready, &read, Long::Always, now)?;
    app.set_scope(&Scope { layer: "personal".into(), caller: String::new() })?;
    assert!(app.things(&find("Charge"), 0)?.is_empty());
    let values = [("draft".into(), json!("layer"), "Text".into())];
    assert!(app.keep(&values, 1, now).is_err());
    assert!(app.kept("draft").is_err());
    app.begin()?;
    assert!(app.commit_with_keep(1, now, &values).is_err());
    app.set_scope(&Scope::default())?;
    app.begin()?;
    app.edit(minutes(140), None)?;
    db.revoke(&ready, &change)?;
    let kept = [("draft".into(), json!("unsaved"), "Text".into())];
    assert_eq!(app.commit_with_keep(7, 0, &kept)?, May::No);
    assert!(app.kept("draft")?.is_none());
    assert_eq!(db.get("Event", "monday")?.unwrap()["end"], 7_200_000);
    let mut watch = app.watch(find("Charge"))?;
    assert_eq!(watch.next_batch()?.changes.len(), 4);
    db.revoke(&ready, &read)?;
    let (mut watch, cleared) = next(watch)?;
    assert!(cleared.initial && cleared.changes.is_empty());
    let cancel = watch.cancel_handle();
    let worker = thread::spawn(move || watch.next_batch());
    cancel.cancel();
    assert!(worker.join().unwrap().is_err());
    Ok(())
}

#[test]
fn field_grants_cover_aliases_sorting_and_continuations() -> Result<()> {
    let dir = tempfile::tempdir_in("/var/tmp")?;
    let db = Store::open(dir.path())?;
    setup(&db)?;
    let socket = dir.path().join("data");
    let _server = Service::start(&db, &socket)?;
    let mut app = Client::connect(&socket, "billing")?;
    let billing = db.bound("billing")?;
    db.grant_read(&billing, "Charge", &Scope::default(), Long::Always, 0, &["start", "end"])?;
    let rows = app.things(&find("Charge"), 0)?;
    assert!(rows.iter().all(|r| r.body.get("job").is_none() && r.body["minutes"].is_number()));
    let mut hidden = find("Charge");
    hidden.filters.push(("job".into(), Is::Same, json!("Atlas")));
    assert!(app.things(&hidden, 0).is_err());
    assert!(app.watch(hidden).is_err());
    let schema = otalk_data::Provider::describe(&mut app, "Charge")?;
    assert!(!schema.fields.iter().any(|f| f.name == "job"));
    let mut query = otalk_store::Query::from(find("Charge"));
    query.sort = Some("job".into());
    assert!(app.page(&query).is_err());
    query.sort = Some("minutes".into());
    query.fields = vec!["minutes".into()];
    query.limit = 2;
    let page = app.page(&query)?;
    assert_eq!(*page.rows[0].body, json!({"minutes":75}));
    assert_eq!(*page.rows[1].body, json!({"minutes":90}));
    query.cursor = page.next;
    let next = app.page(&query)?;
    assert!(next.next.is_none());
    app.begin()?;
    app.edit(minutes(150), None)?;
    app.commit(8, 0)?;
    assert!(app.page(&query).is_err());
    let mut hours = Client::connect(&socket, "hours")?;
    let mut direct = otalk_store::Query::from(find("Event"));
    direct.fields = vec!["place".into()];
    direct.sort = Some("end".into());
    direct.limit = 2;
    let page = hours.page(&direct)?;
    assert_eq!(*page.rows[0].body, json!({"place":"Ferry"}));
    assert_eq!(page.rows[1].id.as_ref(), "wednesday");
    Ok(())
}

#[test]
fn validation_changes_only_a_copy_and_reports_the_current_revision() -> Result<()> {
    use otalk_data::{Mutation, Outcome, Provider};
    let dir = tempfile::tempdir_in("/var/tmp")?;
    let db = Store::open(dir.path())?;
    setup(&db)?;
    let socket = dir.path().join("data");
    let _server = Service::start(&db, &socket)?;
    let mut app = Client::connect(&socket, "billing")?;
    let schema = app.describe("Charge")?;
    assert_eq!(schema.collection, "Event");
    let mapping = schema.mapping.as_ref().unwrap();
    assert_eq!(mapping.id, "billing/Charge");
    assert_ne!(mapping.source_schema, mapping.target_schema);
    assert_eq!(mapping.source_schema.len(), 64);
    let minutes_column = schema.fields.iter().find(|f| f.name == "minutes").unwrap();
    assert_eq!(minutes_column.writes[0].as_ref(), "end");
    let before = db.revision("Event", "monday")?;
    let request = otalk_store::Request::new("agent");
    let writes = [Mutation { expected: before, change: minutes(135), reason: None }];
    assert!(matches!(app.validate(&request, &writes)?, Outcome::Accepted(_)));
    assert_eq!(db.revision("Event", "monday")?, before);
    let first = app.apply(&request, &writes)?;
    assert!(matches!(first, Outcome::Accepted(_)));
    let after = db.revision("Event", "monday")?;
    assert_eq!(first, app.apply(&request, &writes)?);
    assert_eq!(after, db.revision("Event", "monday")?);
    let changed = [Mutation { expected: before, change: minutes(200), reason: None }];
    assert!(app.apply(&request, &changed).is_err());
    assert_eq!(after, db.revision("Event", "monday")?);
    let stale = app.apply(&otalk_store::Request::new("person"), &writes)?;
    assert!(matches!(stale, Outcome::Conflict(c) if c.current>before && c.expected==before));
    Ok(())
}

#[test]
fn a_weekly_watch_resets_after_a_clock_change_and_expires_without_a_write() -> Result<()> {
    let dir = tempfile::tempdir_in("/var/tmp")?;
    let db = Store::open(dir.path())?;
    setup(&db)?;
    let socket = dir.path().join("data");
    let _server = Service::start(&db, &socket)?;
    let app = Client::connect(&socket, "hours")?;
    let mut weekly = app.watch_week(find("Event"), 1)?;
    assert!(weekly.next_batch()?.initial);
    db.clock_changed();
    let (weekly, reset) = next(weekly)?;
    assert!(reset.initial);
    drop(weekly);
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
    let ready = db.bound("hours")?;
    db.grant(&ready, &Access::Read("Event".into()), Long::Quarter, now - 899_000)?;
    let mut timed = app.watch(find("Event"))?;
    assert_eq!(timed.next_batch()?.changes.len(), 4);
    let (_, expired) = next(timed)?;
    assert!(expired.initial && expired.changes.is_empty());
    Ok(())
}

fn stale_after_partial_query(layered: bool, count_only: bool) -> Result<()> {
    let dir = tempfile::tempdir_in("/var/tmp")?;
    let db = Store::open(dir.path())?;
    setup(&db)?;
    let socket = dir.path().join("data");
    let _server = Service::start(&db, &socket)?;
    let (app, kind) = if layered { ("billing", "Charge") } else { ("hours", "Event") };
    let mut client = Client::connect(&socket, app)?;
    let mut old = find(kind);
    old.id = Some("thursday".into());
    assert_eq!(client.things(&old, 0)?.len(), 1);
    db.edit(&[Edit::Change { kind: "Event".into(), id: "thursday".into(), fields: [("end".into(), json!(9_000_000))].into_iter().collect() }], &Who::default())?;
    if count_only {
        assert_eq!(client.count(&find(kind))?, 4);
    } else {
        let mut query = otalk_store::Query::from(find(kind));
        query.sort = Some("id".into());
        query.limit = 1;
        let page = client.page(&query)?;
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].id.as_ref(), "monday");
        assert!(page.next.is_some());
    }
    let field = if layered { ("minutes".into(), json!(160)) } else { ("end".into(), json!(9_600_000)) };
    client.begin()?;
    client.edit(Do::Change { kind: kind.into(), id: "thursday".into(), fields: vec![field] }, None)?;
    assert!(client.commit(1, 0).is_err(), "A hidden row was treated as read.");
    assert_eq!(db.get("Event", "thursday")?.unwrap()["end"], 9_000_000);
    Ok(())
}
#[test]
fn a_direct_page_does_not_observe_the_lookahead() -> Result<()> {
    stale_after_partial_query(false, false)
}
#[test]
fn a_mapped_page_does_not_observe_omitted_rows() -> Result<()> {
    stale_after_partial_query(true, false)
}
#[test]
fn a_count_does_not_observe_the_underlying_rows() -> Result<()> {
    stale_after_partial_query(true, true)
}

#[test]
fn a_consumed_once_grant_can_recover_a_receipt_but_cannot_add_again() -> Result<()> {
    use otalk_data::{Mutation, Outcome, Provider};
    let dir = tempfile::tempdir_in("/var/tmp")?;
    let db = Store::open(dir.path())?;
    let code = r#"app Reminders {
        needs Task add because "Save new reminders in the task list."
        view { Button("Save",press:()=>{add Task(text:"Review")}) }
    }"#;
    let ready = db.bind("reminders", Parts { title: "Reminders".into(), code: code.into(), ..Default::default() }, 0)?;
    let add = Access::Add("Task".into());
    db.grant(&ready, &add, Long::Once, SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64)?;
    let socket = dir.path().join("data");
    let _owner = Service::start(&db, &socket)?;
    let mut client = Client::connect(&socket, "reminders")?;
    let request = otalk_store::Request::new("person");
    let edits = [Mutation { expected: 0, reason: None, change: Do::Add { kind: "Task".into(), body: json!({"text":"Review"}) } }];
    let first = client.apply(&request, &edits)?;
    assert!(matches!(first, Outcome::Accepted(_)));
    client.reconnect()?;
    assert_eq!(client.may(&add)?, May::Ask);
    assert_eq!(first, client.apply(&request, &edits)?);
    assert!(client.apply(&otalk_store::Request::new("person"), &edits).is_err());
    client.set_scope(&Scope { caller: "unrelated".into(), layer: String::new() })?;
    assert!(client.apply(&request, &edits).is_err());
    client.set_scope(&Scope::default())?;
    db.revoke(&ready, &add)?;
    assert!(client.apply(&request, &edits).is_err());
    assert_eq!(db.how_many("Task")?, 1);
    Ok(())
}
