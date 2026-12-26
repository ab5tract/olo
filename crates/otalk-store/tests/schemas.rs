//! Install, change, migrate and re-open independent app schemas.

use jiff::tz::TimeZone;
use otalk_store::*;
use serde_json::{Map, Value as J, json};
use std::sync::Arc;

const HOUR: i64 = 3_600_000;
/// Monday 21 December 2026 in Oslo.
const NOW: i64 = 1_797_807_600_000;

/// Third-party calendar app using its own `Appointment` schema.
const PLANNER: &str = r#"
app Planner {
    needs Appointment read, add, change because "To show your week and let you move things"
    view { for a in Appointment.all() { Button(a.name, press: () => { change a { begins += 1h } because "You dragged {a.name} to a new time" }) }
        Button("New", press: () => { add Appointment(name: "New", begins: now(), minutes: 30) }) }
}
kind Appointment {
    name: Text
    begins: Time
    minutes: Int
}
lens Appointment from Event {
    name = title
    begins = start
    minutes = minutes(from: start, to: end) writes end
    repeat shown one by one
}
"#;

struct World {
    _dir: tempfile::TempDir,
    store: Store,
}

fn world() -> World {
    let dir = tempfile::tempdir_in("/var/tmp").expect("a folder");
    let store = Store::open(dir.path()).expect("a store");
    store.set_zone(TimeZone::get("Europe/Oslo").expect("a zone"));
    World { _dir: dir, store }
}

fn parts(title: &str, code: &str) -> Parts {
    Parts { title: title.into(), code: code.into(), ..Parts::default() }
}

fn change(apps: Vec<To>) -> Change {
    Change { who: "you".into(), sort: "asked".into(), title: "A change".into(), apps, at: NOW, ..Change::default() }
}

impl World {
    fn add(&self, title: &str, code: &str) -> i64 {
        let to = To::New { origin: title.to_lowercase(), auto: false, parts: parts(title, code) };
        match self.store.switch_in(&change(vec![to])) {
            Ok(s) => s.apps[0].app,
            Err(Stop::Broken { problems, .. }) => panic!("{problems}"),
            Err(e) => panic!("{e}"),
        }
    }
    fn alter(&self, app: i64, f: impl FnOnce(&mut Parts)) -> Change {
        let a = self.store.app(app).expect("asked").expect("there");
        let mut p = (*a.version.parts).clone();
        f(&mut p);
        change(vec![To::Parts { app, from: a.version.id, parts: p }])
    }
    fn door(&self, app: i64) -> Door {
        let a = self.store.app(app).expect("asked").expect("there");
        let ready = Arc::new(self.store.ready(a.version.id).expect("it compiles"));
        for need in &ready.program.needs {
            self.store.grant(&ready, &need.access, Long::Always, NOW).unwrap();
        }
        Door::new(&self.store, ready)
    }
    fn event(&self, title: &str, start: i64, end: i64) -> Arc<str> {
        let e = otalk_store::data::adding("Event", json!({ "title": title, "start": start, "end": end, "travel": 15 }));
        self.store.edit(std::slice::from_ref(&e), &you()).expect("added");
        e.id().clone()
    }
    fn body(&self, id: &str) -> J {
        self.store.get("Event", id).expect("asked").expect("there")
    }
}

fn you() -> Who {
    Who { app: "you".into(), why: String::new(), action: 0, at: NOW }
}
fn all(kind: &str) -> Find {
    Find { kind: kind.into(), ..Find::default() }
}
fn set(kind: &str, id: &str, fields: J) -> Do {
    let J::Object(m) = fields else { panic!("fields") };
    Do::Change { kind: kind.into(), id: id.into(), fields: m.into_iter().map(|(k, v)| (k.into(), v)).collect() }
}
fn said(text: &str, form: &str) -> Said {
    Some((text.into(), form.into()))
}
#[test]
fn a_change_is_switched_in_whole_or_not_at_all() {
    let w = world();
    let sounds = w.add(
        "Sounds",
        "app Sounds {\n keep names: List<Text> = [] \"The names of your sounds\"\n offer fn sounds() -> List<Text> \"The sounds you made\" { names }\n view { Text(\"{names.count}\") } }",
    );
    let game = w.add("Game", "app Game {\n needs Sounds.sounds because \"To play the sounds you made\"\n view { for s in Sounds.sounds() ?? [] { Text(s) } } }");
    // Invalid code changes nothing in either app.
    let mut c = w.alter(sounds, |p| p.title = "Noises".into());
    c.apps.extend(w.alter(game, |p| p.code = "app Game { view { Text(5) }".into()).apps);
    assert!(matches!(w.store.switch_in(&c), Err(Stop::Broken { .. })));
    assert_eq!(w.store.app(sounds).expect("asked").expect("there").version.parts.title, "Sounds");
    // Reject removing an offer that another installed app depends on.
    let less = w.alter(sounds, |p| p.code = "app Sounds { view { Text(\"none\") } }".into());
    let Err(Stop::Needed { by, .. }) = w.store.switch_in(&less) else { panic!("it should be stopped") };
    assert_eq!(&*by, "Game");
    // Allow removing an offer when both apps update atomically together.
    let mut both = less;
    both.apps.extend(w.alter(game, |p| p.code = "app Game { view { Text(\"quiet\") } }".into()).apps);
    let done = w.store.switch_in(&both).expect("switched in");
    // Undoing the multi-app change rolls back both apps even after a later edit to one.
    let later = w.store.switch_in(&w.alter(game, |p| p.title = "My game".into())).expect("switched in");
    let plan = w.store.plan_undo(done.change).expect("a plan");
    assert_eq!((plan.with.len(), plan.with[0].id, plan.to.len()), (1, later.change, 2));
    w.store.undo(done.change, NOW).expect("undone");
    let g = w.store.app(game).expect("asked").expect("there");
    assert!(g.version.parts.code.contains("Sounds.sounds()") && g.version.parts.title == "Game");
    // Reject changes computed against a stale base version.
    let old = w.alter(game, |p| p.title = "x".into());
    w.store.switch_in(&w.alter(game, |p| p.title = "y".into())).expect("switched in");
    assert!(matches!(w.store.switch_in(&old), Err(Stop::Moved { .. })));
}

#[test]
fn going_back_puts_private_data_back_only_if_its_shape_changed() {
    let w = world();
    let code = "app Game {\n keep best = 0 \"Your best score\"\n keep name = \"\" \"Your name\"\n view { Text(\"{best} {name}\") } }";
    let app = w.add("Game", code);
    let int = Arc::<str>::from("Int");
    let text = Arc::<str>::from("Text");
    w.door(app).keep(&[("best".into(), json!(40), int.clone()), ("name".into(), json!("Ann"), text.clone())], 1, NOW).expect("kept");
    let new = code.replace("keep best = 0 \"Your best score\"", "keep best: List<Int> = [] \"Your best scores\"\n convert best(old: Int) { [old] }").replace("{best}", "{best.count}");
    let two = w.store.switch_in(&w.alter(app, |p| p.code = new)).unwrap_or_else(|e| panic!("{e:?}"));
    // App migrates private data to the new schema on upgrade.
    let mut upgraded = w.door(app);
    assert_eq!(upgraded.kept("best").unwrap().unwrap().0, json!(40));
    assert_eq!(upgraded.kept("name").unwrap().unwrap().0, json!("Ann"));
    upgraded.keep(&[("best".into(), json!([40, 60]), "List<Int>".into()), ("name".into(), json!("Bo"), text)], 2, NOW).expect("kept");
    let plan = w.store.plan_undo(two.change).expect("a plan");
    assert_eq!(plan.lose, ["Game goes back to its earlier data: Your best score."]);
    let undone = w.store.undo(two.change, NOW).expect("undone");
    let mut door = w.door(app);
    assert_eq!(door.kept("best").expect("asked"), Some((json!(40), int)));
    assert_eq!(door.kept("name").expect("asked").expect("there").0, json!("Bo"));
    // Re-applying after undo preserves all migrated data.
    w.store.undo(undone.change, NOW).expect("undone");
    assert_eq!(w.door(app).kept("best").expect("asked").expect("there").0, json!([40, 60]));
}

const KITCHEN: &str = "app Kitchen {\n needs Recipe read, add because \"To keep your recipes in one place\"\n view { for r in Recipe.all() { Text(r.name) }\n Button(\"New\", press: () => { add Recipe(name: \"x\", minutes: 5) }) } }\nkind Recipe {\n name: Text\n minutes: Int }\n";

#[test]
fn a_kind_in_a_new_shape_leaves_other_apps_working() {
    let w = world();
    let a = w.add("Kitchen", KITCHEN);
    let b = w.add("Dinner", &KITCHEN.replace("app Kitchen", "app Dinner"));
    let mut one = w.door(a);
    one.begin();
    one.edit(Do::Add { kind: "Recipe".into(), body: json!({ "name": "Soup", "minutes": 30 }) }, None).expect("added");
    one.commit(1, NOW).expect("committed");
    let mut two = w.door(b);
    two.begin();
    two.edit(Do::Add { kind: "Recipe".into(), body: json!({"name":"Stale","minutes":15}) }, None).expect("staged");
    // A migration must explain how older clients still read this field.
    let turned = KITCHEN.replace(" minutes: Int }", " minutes: Duration }").replace("minutes: 5", "minutes: 5min");
    let Err(Stop::Broken { problems, .. }) = w.store.switch_in(&w.alter(a, |p| p.code = turned.clone())) else { panic!("it needs a lens") };
    assert!(problems.contains("lens OldRecipe from Recipe"), "{problems}");
    let with = format!("{turned}kind OldRecipe {{\n name: Text\n minutes: Int }}\nlens OldRecipe from Recipe {{\n name = name\n minutes = minutes / 1min }}\n");
    let done = w.store.switch_in(&w.alter(a, |p| p.code = with)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(two.commit(2, NOW).unwrap(), May::No);
    let soup = w.door(a).things(&all("Recipe"), NOW).expect("asked");
    assert_eq!(soup.len(), 1);
    assert_eq!(*soup[0].body, json!({ "name": "Soup", "minutes": 1_800_000 }));
    // The already-open client refreshes its mapping without a restart.
    assert_eq!(*two.things(&all("Recipe"), NOW).expect("asked")[0].body, json!({ "name": "Soup", "minutes": 30 }));
    two.begin();
    two.edit(Do::Add { kind: "Recipe".into(), body: json!({ "name": "Pie", "minutes": 90 }) }, None).expect("added");
    two.commit(2, NOW).expect("committed");
    assert_eq!(w.door(a).things(&all("Recipe"), NOW).expect("asked")[1].body["minutes"], json!(5_400_000));
    // Undoing restores the previous schema cleanly, including newly added records.
    w.store.undo(done.change, NOW).expect("undone");
    let all_of: Vec<J> = w.door(a).things(&all("Recipe"), NOW).expect("asked").iter().map(|s| s.body["minutes"].clone()).collect();
    assert_eq!(all_of, [json!(30), json!(90)]);
    assert_eq!(two.things(&all("Recipe"), NOW).unwrap()[1].body["minutes"], json!(90));
}

#[test]
fn two_ideas_of_a_recipe_stay_apart() {
    let w = world();
    w.add("Kitchen", KITCHEN);
    let b = w.add("Baking", &KITCHEN.replace("app Kitchen", "app Baking").replace("minutes: Int", "minutes: Text").replace("minutes: 5", "minutes: \"5\""));
    let door = w.door(b);
    assert_eq!(&*door.ready.vias["Recipe"].kind, "Baking.Recipe");
}

const SHELF: &str = r#"app Shelf {
    needs Book read, add, change because "To keep your books"
    action put(title: Text, pages: Int) { add Book(title: title, pages: pages) }
    action turn(b: Book) { change b { read += 10 } }
    view { for b in Book.all() { Row(press: () => put(b.title, b.pages), double_press: () => turn(b)) { Text(b.title) } } }
}
kind Book {
    title: Text
    pages: Int
    read: Int = 0
    must title.trim() != "" because "A book has a title"
    must read >= 0 && read <= pages because "You can't have read more pages than there are"
    unique title because "You have that book already"
}
"#;

/// Verifies store invariants are enforced regardless of which app or user writes.
#[test]
fn nothing_is_stored_that_breaks_a_rule() {
    let w = world();
    let shelf = w.add("Shelf", SHELF);
    let mut door = w.door(shelf);
    let book = |title: &str, pages: i64, read: i64| Do::Add { kind: "Book".into(), body: json!({ "title": title, "pages": pages, "read": read }) };
    door.begin();
    let id = door.edit(book("Emma", 400, 0), None).expect("a good one");
    // Reject duplicate unique values before committing.
    assert_eq!(door.edit(book(" emma", 200, 0), None).unwrap_err(), "You have that book already.");
    assert!(door.broken.is_some());
    door.commit(2, NOW).expect("stored");
    door.begin();
    assert_eq!(door.edit(book("", 10, 0), None).unwrap_err(), "A book has a title.");
    assert_eq!(door.edit(book("Emma", 10, 0), None).unwrap_err(), "You have that book already.");
    let too_far = "You can't have read more pages than there are.";
    assert_eq!(door.edit(set("Book", &id, json!({ "read": 401 })), None).unwrap_err(), too_far);
    door.edit(set("Book", &id, json!({ "read": 400 })), None).expect("the last page");
    // Validate invariants against the merged post-edit record state.
    assert_eq!(door.edit(set("Book", &id, json!({ "pages": 300 })), None).unwrap_err(), too_far);
    door.commit(4, NOW).expect("stored");

    // Enforce invariants identically on manual edits and built-in apps.
    let e = Edit::Change { kind: "Book".into(), id: id.clone(), fields: Map::from_iter([("read".into(), json!(-1))]) };
    assert_eq!(w.store.would_break(&e).expect("looked").expect("it does").to_string(), too_far);
    assert_eq!(w.store.edit(&[e], &you()).unwrap_err().to_string(), too_far);
    let lunch = w.event("Lunch", NOW, NOW + HOUR);
    let e = Edit::Change { kind: "Event".into(), id: lunch.clone(), fields: Map::from_iter([("end".into(), json!(NOW - HOUR))]) };
    assert_eq!(w.store.edit(&[e], &you()).unwrap_err().to_string(), "An event can't end before it starts.");
    assert_eq!(w.body(&lunch)["end"], json!(NOW + HOUR), "nothing of it was stored");

    // Reject invalid writes through a lens using the same plain-English reason.
    let app = w.add("Jonas's calendar", PLANNER);
    let mut theirs = w.door(app);
    theirs.things(&all("Appointment"), NOW).expect("asked");

    theirs.begin();
    let why = said("You made it shorter", "at 1");
    let e = theirs.edit(set("Appointment", &lunch, json!({ "minutes": -10 })), why).unwrap_err();
    assert_eq!(e, "An event can't end before it starts.");
}

/// Verifies an app version adding stricter invariants cannot switch in if existing data violates
/// them.
#[test]
fn a_new_rule_fits_what_is_there() {
    let w = world();
    let shelf = w.add("Shelf", SHELF);
    let e = |t: &str, n: i64| otalk_store::data::adding("Book", json!({ "title": t, "pages": n, "read": 0 }));
    w.store.edit(&[e("Emma", 400), e("Poems", 12)], &you()).expect("two books");
    let strict = SHELF.replace("    unique", "    must pages >= 50 because \"A book has fifty pages at least\"\n    unique");
    let c = w.alter(shelf, |p| p.code = strict.clone());
    let stop = w.store.switch_in(&c).err().expect("one of them is too thin");
    assert!(matches!(&stop, Stop::Stricter { many: 1, .. }), "{}", stop.diagnostics());
    assert_eq!(stop.to_string(), "Shelf has a rule for books that one book of yours breaks.");
    assert_eq!(w.store.rules("Book").expect("asked").len(), 3, "the rules are as they were");
    let loose = strict.replace(">= 50", ">= 5");
    let c = w.alter(shelf, |p| p.code = loose);
    w.store.switch_in(&c).expect("it fits");
    let rules = w.store.rules("Book").expect("asked");
    assert_eq!(rules.len(), 4);
    assert!(rules.iter().all(|(_, by)| *by == Some(shelf)));
    assert!(w.store.faults("Book").expect("asked").is_empty());
}

#[test]
fn a_direct_or_chained_upgrade_is_previewed_in_isolation() {
    let first = r#"app Ledger {
        needs Reading read because "Read the meter."
        view { for r in Reading.all() { Text(r.name) } }
    }
    kind Reading {
        name: Text
        minutes: Int
    }"#;
    let second = format!("{}\nkind Whole {{ name: Text\n minutes: Int }}\nlens Whole from Reading {{ name = name\n minutes = minutes * 1 }}", first.replace("minutes: Int", "minutes: Num"));
    let third = format!(
        "{}\nkind Whole {{ name: Text\n minutes: Int }}\nkind Fractional {{ name: Text\n minutes: Num }}\nlens Whole from Reading {{ name = name\n minutes = minutes / 1min }}\nlens Fractional from Reading {{ name = name\n minutes = minutes / 1min }}",
        first.replace("minutes: Int", "minutes: Duration")
    );
    for skip in [false, true] {
        let w = world();
        let owner = w.add("Ledger", first);
        let reader = w.add("Meter", &first.replace("app Ledger", "app Meter"));
        let mut old = w.door(reader);
        let add = Edit::Add { kind: "Reading".into(), id: "old".into(), body: json!({"name":"Old","minutes":30,"extra.attachment":"meter.png"}) };
        w.store.edit(&[add], &you()).unwrap();
        if !skip {
            w.store.switch_in(&w.alter(owner, |parts| parts.code = second.clone())).expect("second schema");
        }
        let change = w.alter(owner, |parts| parts.code = third.clone());
        let before = w.store.shared_revision().unwrap();
        let plan = w.store.preview_change(&change).expect("migration preview");
        assert_eq!(plan.converted.get("Reading"), Some(&1));
        let field = plan.fields.iter().find(|f| f.field == "minutes").unwrap();
        assert_eq!(field.before.as_deref(), Some(if skip { "Int" } else { "Num" }));
        assert_eq!(field.after.as_deref(), Some("Duration"));
        assert_eq!(before, w.store.shared_revision().unwrap());
        assert_eq!(old.things(&all("Reading"), NOW).unwrap()[0].body["minutes"], 30);
        w.store.switch_in(&change).expect("third schema");
        let stored = w.store.get("Reading", "old").unwrap().unwrap();
        assert_eq!(stored["minutes"], 1_800_000);
        assert_eq!(stored["extra.attachment"], "meter.png");
        assert_eq!(old.things(&all("Reading"), NOW).unwrap()[0].body["minutes"], 30);
    }
}

#[test]
fn recursive_and_ambiguous_lenses_never_replace_an_existing_schema() {
    let w = world();
    let app = w.add("Kitchen", KITCHEN);
    let before = w.store.app(app).unwrap().unwrap().version;
    let kinds = r#"
        kind ItemA { name: Text }
        kind ItemB { name: Text }
        lens ItemA from ItemB { name = name }"#;
    for next in ["lens ItemB from ItemA { name = name }", "lens ItemA from Recipe { name = name }"] {
        let change = w.alter(app, |p| p.code = format!("{KITCHEN}\n{kinds}\n{next}"));
        assert!(w.store.preview_change(&change).is_err());
        assert!(w.store.switch_in(&change).is_err());
        assert_eq!(w.store.app(app).unwrap().unwrap().version, before);
    }
}
