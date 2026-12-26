use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

use otalk_check::{Expectation, Fixture, Options, Runner, Status, Step, compare, preview, preview_with};
use otalk_lang::{Inputs, Program};
use serde_json::json;

fn program(source: &str, checks: &str) -> Arc<Program> {
    Arc::new(otalk_lang::compile(Inputs { app: source, checks, ..Default::default() }).unwrap_or_else(|e| panic!("{}", e.show())))
}

fn counter(step: u32, checks: &str) -> Arc<Program> {
    program(
        &format!(
            r#"app Tally {{
    state count = 0
    view {{
        Column(gap: 8) for line tally {{
            Text("{{count}}", name: "total", id: "total")
            Button("Add", press: () => {{ count += {step} }}, id: "plus")
        }}
    }}
}}"#
        ),
        checks,
    )
}

const FIVE: &str = r#"check tally "Count by five" {
    expect screen.number("total") == 0
    click("Add")
    expect screen.number("total") == 5
}"#;

#[test]
fn only_the_requested_failure_proves_the_change() {
    let options = Options::default();
    let mut want = Expectation { rule: "tally".into(), name: "Count by five".into(), assertion: r#"screen.number("total") == 5"#.into() };
    let proof = compare(counter(1, FIVE), counter(5, FIVE), &options, std::slice::from_ref(&want));
    assert!(proof.passed(), "{proof:?}");
    let other = compare(counter(5, FIVE), counter(5, FIVE), &options, std::slice::from_ref(&want));
    assert!(!other.passed());
    let broken = FIVE.replace("click(\"Add\")", "click(\"Missing\")");
    let setup = compare(counter(1, &broken), counter(5, &broken), &options, std::slice::from_ref(&want));
    assert_eq!(setup.before.evidence[0].status, Status::Inconclusive);
    assert!(!setup.passed());
    let skipped = FIVE.replace("expect screen.number(\"total\") == 5", "if screen.number(\"total\") == 1 { expect screen.number(\"total\") == 5 }");
    let skipped = compare(counter(1, &skipped), counter(5, &skipped), &options, std::slice::from_ref(&want));
    assert!(skipped.after.passed());
    assert!(!skipped.passed());
    want.assertion = r#"screen.number("total") == 0"#.into();
    assert!(!compare(counter(1, FIVE), counter(5, FIVE), &options, &[want]).passed());
}

#[test]
fn cache_only_reuses_identical_inputs_and_a_cancelled_suite_releases_its_worker() {
    let runner = Runner::new(1);
    let p = counter(5, &format!("{FIVE}\ncheck tally \"Start over\" {{ expect screen.number(\"total\") == 0 }}"));
    let mut options = Options::default();
    let first = runner.submit(p.clone(), options.clone());
    let steps: Vec<_> = first.progress.iter().collect();
    assert_eq!(steps.last().unwrap().done, 2);
    let initial = first.wait();
    assert!(initial.passed(), "{initial:?}");
    assert!(runner.run(p.clone(), &options).cached);
    options.kit_api += 1;
    assert!(!runner.run(p.clone(), &options).cached);
    options.schemas.insert("Minutes".into(), "changed".into());
    assert!(!runner.run(p.clone(), &options).cached);
    options.seed += 1;
    assert!(!runner.run(p.clone(), &options).cached);
    options.cancel.store(true, Ordering::Relaxed);
    let result = runner.run(p.clone(), &options);
    assert_eq!(result.evidence[0].status, Status::Cancelled);
    options.cancel = Default::default();
    options.timeout = Duration::ZERO;
    assert_eq!(runner.run(p.clone(), &options).evidence[0].status, Status::TimedOut);
    let rerun = runner.run(p, &Options { rerun: true, ..Default::default() });
    assert_eq!(rerun, initial);
}

#[test]
fn a_preview_uses_visible_controls_and_starts_clean_every_time() {
    let p = counter(5, FIVE);
    let steps = [Step::Click { key: "plus".into() }, Step::Advance { millis: 1500 }, Step::Expect { key: "total".into(), text: "5".into() }];
    let fixture = Fixture::default();
    let previewed = preview(p.clone(), &fixture, &steps).unwrap();
    assert!(previewed.view.walk().any(|n| n.text() == "5"));
    let untouched = preview(p.clone(), &fixture, &[]).unwrap();
    assert!(untouched.view.walk().any(|n| n.text() == "0"));
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(true));
    assert!(preview_with(p, &fixture, &steps, &[], cancel).is_err());
}

#[test]
fn a_mutation_stays_inside_the_disposable_door() {
    let p = program(
        r#"app Log {
    needs Item read, add because "Keep a list of chores."
    view {
        Column(gap: 8) {
            Text("{Item.all().count}", id: "total")
            Button("Append", id: "add", press: () => { add Item(name: "Sweep") })
        }
    }
}
kind Item { name: Text }"#,
        "",
    );
    let mut fixture = Fixture::default();
    fixture.rows.insert("Item".into(), vec![json!({"id":"first","name":"Paint"})]);
    let steps = [Step::Click { key: "add".into() }, Step::Expect { key: "total".into(), text: "2".into() }];
    let first = preview(p.clone(), &fixture, &steps).unwrap();
    let second = preview(p, &fixture, &steps).unwrap();
    assert_eq!(first.effects.len(), 1);
    assert_eq!(first.effects, second.effects);
}

#[test]
fn a_check_reads_its_staged_record_and_discards_a_failed_add() {
    let p = program(
        r#"app Meals {
            needs Item read, add because "Count the dishes for dinner."
            state counted = 0
            action append(divisor: Int) {
                add Item(name: "Soup")
                counted = Item.all().count / divisor
            }
            view {
                Text("{counted}", name: "Counted")
                Text("{Item.all().count}", name: "Dishes")
                Button("Save", press: () => append(1))
                Button("Fail", press: () => append(0))
            }
        }
        kind Item { name: Text }"#,
        r#"check meals "Read during the add" {
            click("Save")
            expect screen.text("Counted") == "1"
            click("Fail")
            expect screen.text("Dishes") == "2"
        }"#,
    );
    let (mut runtime, recording) = otalk_check::interactive(p, &Fixture::default(), &[]).unwrap();
    assert!(runtime.run_check(0).unwrap_err().say.contains("zero"));
    let view = runtime.render(600., 400.).unwrap();
    assert_eq!(view.nodes[0].text(), "1");
    assert_eq!(view.nodes[1].text(), "1");
    assert!(matches!(recording.take().as_slice(), [otalk_check::Proposal::Add { kind, .. }] if kind == "Item"));
}

#[test]
fn the_preview_records_effects_but_hides_passwords() {
    let p = program(
        r#"app Ticket {
        needs notices because "Show when a ticket changes."
        state secret = ""
        view {
            Field(secret, secret: true, id: "code", name: "Access code", change: value => { secret = value })
            Button("Notify", id: "notify", press: () => notify("Ticket changed"))
        }
    }"#,
        "",
    );
    let result = preview(p, &Fixture::default(), &[Step::Fill { key: "code".into(), text: "synthetic-only".into() }, Step::Click { key: "notify".into() }]).unwrap();
    assert!(!json!(result).to_string().contains("synthetic-only"));
    assert_eq!(result.effects, [otalk_check::Proposal::Notification { text: "Ticket changed".into() }]);
}

#[test]
fn an_interactive_preview_opens_once_and_notifies_its_observer_until_close() {
    use otalk_check::Proposal::Notification;
    use std::sync::mpsc::TryRecvError;
    let p = program(
        r#"app Ticket {
            needs notices because "Confirm ticket changes."
            on open { notify("Opened") }
            view { Button("Change", id: "change", press: () => notify("Changed")) }
        }"#,
        "",
    );
    let (mut app, recorder) = otalk_check::interactive(p, &Fixture::default(), &[]).unwrap();
    let notices = recorder.subscribe();
    assert_eq!(notices.try_recv(), Err(TryRecvError::Empty));
    app.open().unwrap();
    let view = app.render(600., 400.).unwrap();
    let button = view.walk().find(|n| n.key == "change").unwrap();
    app.invoke(button.callbacks["press"], &[]).unwrap();
    assert_eq!(notices.try_recv(), Ok(()));
    assert_eq!(notices.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(recorder.snapshot(), [Notification { text: "Opened".into() }, Notification { text: "Changed".into() }]);
    drop(app);
    assert_eq!(notices.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(recorder.take().len(), 2);
    assert!(recorder.snapshot().is_empty());
}

#[test]
fn parallel_checks_isolate_every_case_and_return_evidence_in_source_order() {
    let app = r#"app ListApp {
    needs Item read, add because "Add a test item."
    state count = 0
    view {
        Column {
            Text("{Item.all().count}", name: "items")
            Text("{count}", name: "count")
            Button("Add", press: () => { add Item(name: "tea"); count += 1 })
        }
    }
}
kind Item { name: Text }"#;
    let checks = (0..24)
        .map(|i| {
            format!(
                r#"check fresh "Case {i}" {{
        expect screen.number("items") == 0
        expect screen.number("count") == 0
        click("Add")
        expect screen.number("items") == 1
        expect screen.number("count") == 1
    }}
"#
            )
        })
        .collect::<String>();
    let compiled = program(app, &checks);
    let one = Runner::new(1).run(compiled.clone(), &Options::default());
    assert!(one.passed(), "{one:?}");
    let job = Runner::new(4).submit(compiled, Options::default());
    let updates: Vec<_> = job.progress.iter().collect();
    assert_eq!(updates.len(), 48);
    assert!(updates.windows(2).all(|pair| pair[0].done <= pair[1].done));
    assert_eq!(updates.last().unwrap().done, 24);
    let many = job.wait();
    assert_eq!(many, one);
    for (i, case) in many.evidence.iter().enumerate() {
        assert_eq!(case.name, format!("Case {i}"));
        assert_eq!(case.effects.len(), 1);
    }
}

#[test]
fn a_draft_and_its_baseline_can_be_reused_only_with_exact_inputs() {
    let runner = Runner::new(2);
    let before = counter(1, r#"check tally "Open" { expect screen.number("total") == 0 }"#);
    let after = counter(5, FIVE);
    let mut opts = Options::default();
    assert!(runner.run(before.clone(), &opts).passed());
    assert!(runner.run(after.clone(), &opts).passed());
    assert!(runner.run(before, &opts).cached);
    assert!(runner.run(after.clone(), &opts).cached);
    opts.access = "new grant".into();
    assert!(!runner.run(after.clone(), &opts).cached);
    opts.dependency_revisions.insert("calendar".into(), "v2".into());
    assert!(!runner.run(after.clone(), &opts).cached);
    opts.clock += 100;
    assert!(!runner.run(after.clone(), &opts).cached);
    opts.timezone = "UTC".into();
    assert!(!runner.run(after.clone(), &opts).cached);
    opts.rerun = true;
    assert!(!runner.run(after.clone(), &opts).cached);
    opts.rules = vec!["tally".into()];
    assert!(!runner.run(after.clone(), &opts).cached);
    opts.rules.clear();
    opts.rerun = false;
    assert!(!runner.run(after, &opts).cached);
    let failed = counter(1, FIVE);
    for _ in 0..2 {
        let result = runner.run(failed.clone(), &opts);
        assert!(!result.passed() && !result.cached);
    }
}
