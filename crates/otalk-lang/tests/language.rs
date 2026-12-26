use otalk_lang::problem::apply_fixes;
use otalk_lang::types::{Field, Record, Type, Types};
use otalk_lang::{Inputs, Interface, compile};

const HOURS: &str = r#"app Hours {
    setting share: Int in 1...4 = 1 { for line hours.rate }
    keep notes: List<Text> limit 40 "Draft entry notes"
    state entries = [120, 75, 90, 120]
    fn total() -> Int for line hours.week.totals { entries.sum * share }
    view for line hours.week.view { Text("{total()}") }
}"#;
const CHECKS: &str = r#"check hours.week.totals "Monday through Thursday" { expect screen.has("405") }"#;

fn sprites() -> Interface {
    let field = |n: &str, ty| Field { name: n.into(), ty, default: None, about: None, extra: false };
    let mut types = Types::default();
    types.records.push(Record { name: "Character".into(), fields: vec![field("name", Type::Text), field("picture", Type::Picture)], shared: false, own: false, rules: vec![] });
    let offer = otalk_lang::check::Offer { name: "characters".into(), about: "The characters you drew".into(), params: vec![], result: Type::list(Type::Record(0)), acts: false, func: 0 };
    Interface { app: "Sprites".into(), offers: vec![offer], types }
}

fn build(app: &str, checks: &str) -> Result<otalk_lang::Program, String> {
    let others = [sprites()];
    compile(Inputs { app, checks, others: &others, trying: false }).map_err(|f| f.show())
}

fn ok(app: &str, checks: &str) -> otalk_lang::Program {
    build(app, checks).unwrap_or_else(|e| panic!("{e}"))
}

/// Verifies plain identifiers work as match guards and inline lambdas still parse inside match
/// arms.
#[test]
fn a_case_can_depend_on_a_plain_name() {
    let app = r#"app A {
        title "A"
        state on = true
        state all = [1, 2]
        state n = 0
        on key(k) {
            match k.name {
                "a" if on => n = 1
                "b" if k.ctrl && on => n = 2
                "c" if (on) => { n = 3 }
                "d" if all.any(x => x > 1) => n = 4
                _ => {}
            }
        }
        view { Text("{n}") }
    }"#;
    if let Err(e) = compile(Inputs { app, checks: "", others: &[], trying: false }) {
        panic!("{}", e.show());
    }
}

/// Verifies overload/duplicate diagnostics and separate check-helper scoping so check steps like
/// `choose("File")` never collide with app functions.
#[test]
fn two_functions_with_one_name_are_told() {
    let app = "app A { title \"A\" fn site(a: Text) -> Text { a } fn go() -> Int { 1 } view { Text(site(\"a\")) } }";
    let checks = "fn site() { click(\"a\") }\nfn go(to: Text, n: Int) { site() }\ncheck a \"x\" { go(\"b\", 1)\n expect screen.has(\"a\") }";
    let r = compile(Inputs { app, checks, others: &[], trying: false });
    r.unwrap_or_else(|e| panic!("{}", e.show()));
    let wrong = |app: &str, checks: &str| compile(Inputs { app, checks, others: &[], trying: false }).expect_err("refused").show();
    let twice = wrong(app, &format!("fn site() {{ click(\"b\") }}\n{checks}"));
    assert!(twice.contains("There are two functions called `site` in the checks."), "{twice}");
    let twice = wrong(&app.replace("fn go()", "fn site() -> Int { 2 } fn go()"), checks);
    assert!(twice.contains("There are two things called `site`."), "{twice}");
}

#[test]
fn comments_and_spacing_leave_fingerprints_alone() {
    let a = ok(HOURS, CHECKS).facts;
    let b = ok(&HOURS.replace("entries.sum", "/* total */ entries.sum "), CHECKS).facts;
    let c = ok(&HOURS.replace("entries.sum", "1 + entries.sum"), CHECKS).facts;
    for key in ["hours.week.totals", "hours.week.view"] {
        assert_eq!(a.lines[key].fingerprint, b.lines[key].fingerprint);
        assert_ne!(a.lines[key].fingerprint, c.lines[key].fingerprint);
    }
}

/// Wraps `members` and `view` in a minimal test `app` skeleton.
fn app(members: &str, view: &str) -> String {
    format!("app A {{\n{members}\nview {{ {view} }}\n}}\n")
}

/// Asserts `source` triggers diagnostic `says` and that applying its suggested fix compiles
/// cleanly.
fn wrong(source: &str, says: &str) {
    let others = [sprites()];
    let inputs = Inputs { app: source, checks: "", others: &others, trying: false };
    let failed = match compile(inputs) {
        Ok(_) => panic!("this compiled, but should say: {says}\n{source}"),
        Err(f) => f,
    };
    let shown = failed.show();
    assert!(shown.contains(says), "wanted: {says}\ngot:\n{shown}\n\n{source}");
    if failed.problems.iter().all(|p| p.fix.is_some()) {
        let mut fixed = source.to_string();
        for _ in 0..3 {
            match compile(Inputs { app: &fixed, checks: "", others: &others, trying: false }) {
                Ok(_) => return,
                Err(f) => fixed = apply_fixes(&f.problems, &fixed),
            }
        }
        // Subsequent diagnostics may still surface after fixing, but the original error must be
        // resolved.
        if let Err(f) = compile(Inputs { app: &fixed, checks: "", others: &others, trying: false }) {
            assert!(!f.show().contains(says), "the fix doesn't help:\n{}\n\n{fixed}", f.show());
        }
    }
}

#[test]
fn context_menu_and_drag_limits_count_utf8_bytes() {
    let menu = |items: &str| app("", &format!(r#"Text("Note", context: [{items}], choose: i => {{}})"#));
    let labels = |n| vec![format!(r#""{}""#, "é".repeat(80)); n].join(", ");
    ok(&menu(&labels(32)), "");
    wrong(&menu(&labels(33)), "up to 32 items");
    for item in [r#""""#, r#""   ""#, r#""First\nSecond""#, &format!(r#""{}a""#, "é".repeat(80))] {
        wrong(&menu(item), "nonblank label");
    }
    wrong(&app("", r#"Text("Note", context: ["Pin"])"#), "needs both `context`");
    wrong(&app("", r#"Text("Note", choose: i => {})"#), "needs both `context`");
    let drag = |text: &str| app("", &format!(r#"Text("Note", drag: "{text}")"#));
    ok(&drag(&"é".repeat(512)), "");
    wrong(&drag(&"é".repeat(513)), "1 to 1024 UTF-8 bytes");
    wrong(&drag(""), "1 to 1024 UTF-8 bytes");
    wrong(&app("state n = 0", r#"Text("Note", drop: t => n = t)"#), "a Text");
    wrong(&app("", r#"Icon("trash", drag: "bin")"#), "needs a name");
}

#[test]
fn mistakes_get_a_useful_answer() {
    let t = "Text(\"x\")";
    // Names and types
    wrong(&app("state a = 1", "Text(a)"), "This is an Int, but a Text is needed here.");
    wrong(&app("state name = \"\"", "Text(nme)"), "did you mean `name`");
    wrong(&app("state a: Float = 1", t), "did you mean `Num`");
    wrong(&app("state xs: List<Int> = []", "Text(\"{xs.length}\")"), "did you mean `count`");
    wrong(&app("state xs = []", t), "The type can't be inferred from this value");
    wrong(&app("state x: Int = 2.5", t), "round it");
    wrong(&app("state x: Text? = none", "Text(x)"), "It may be missing.");
    wrong(&app("state x: Text? = none", "Text(x.upper)"), "ask only if it's there");
    wrong(&app("state x: Text? = none", "if x { Text(\"y\") }"), "ask whether it is there");
    wrong(&app("state x = null", t), "There is no `null`.");
    wrong(&app("fn f() -> Int { \"a\" }", t), "This is a Text, but an Int is needed here.");
    wrong(&app("fn f() { 1 + 2 }", t), "Say what `f` returns.");
    wrong(&app("fn f(a: Int) -> Int { if a > 1 { return 2 } }", t), "Say what the value is otherwise.");
    wrong(&app("state w = 5", "Text(\"Wave \" + w)"), "Put values into a text with braces");
    // Function sort restrictions
    wrong(&app("state n = 0\nfn f() -> Int { n = 1; n }", t), "A `fn` can't change `n`.");
    wrong(&app("state n = 0\naction up() { n += 1 }", "up()"), "A `view` can't do `up`, which changes something");
    wrong(&app("task go() { wait(1s) }\non open() { go() }", t), "start it and continue");
    wrong(&app("action go() { wait(1s) }", t), "Only a `task` can wait");
    wrong(&app("setting n: Int in 1...3 = 1 { for line a1 }\non open() { n = 2 }", t), "which only the user can change");
    wrong(&app("on open() { let a = 1; a += 1 }", t), "declare it with `var a = …`");
    wrong(&app("state xs = [1]\non open() { for x in xs { x += 1 } }", t), "write `for var x in …`");
    wrong(&app("record R { n: Int }\nstate rs = [R(n: 1)]", "for r in rs { Button(\"up\", press: () => r.n += 1) }"), "is a copy here");
    // Access
    wrong(&app("on open() { notify(\"Entry saved\") }", t), "`needs notices because");
    wrong(&app("needs notices\non open() { notify(\"Entry saved\") }", t), "This permission has no reason.");
    wrong(&app("needs notices because \"Needed\"\non open() { notify(\"Entry saved\") }", t), "This isn't a reason.");
    wrong(&app("needs notices because \"So you hear the shots\"", t), "never uses it");
    let more = app("needs Event read, change, delete because \"To count your events\"", "Text(\"{Event.count()}\")");
    let e = compile(Inputs { app: &more, checks: "", others: &[], trying: false }).expect_err("it never changes one");
    assert!(e.show().contains("asks to change and delete here, but never does"), "{}", e.show());
    let fixed = apply_fixes(&e.problems, &more);
    assert!(fixed.contains("needs Event read because \"To count your events\""), "{fixed}");
    ok(&fixed, "");
    wrong(&app("needs Event read because \"To show your days to you\"", "for e in Event.all { Button(e.title, press: () => e.title = \"\") }"), "is a copy here");
    wrong(&app("needs Event read because \"To show your days to you\"", "for e in Event.all { Button(e.title, press: () => { change e { title = \"\" } }) }"), "`needs Event change because");
    wrong(&app("needs Event(start, end) read because \"To see when you are busy\"", "for e in Event.all { Text(e.title) }"), "only asked for start and end");
    wrong(&app("keep n: Int = 0", t), "Describe `n` in a sentence.");
    // Elements
    wrong(&app("", "VStack { Text(\"a\") }"), "did you mean `Column`");
    wrong(&app("", "Column(spacing: 4) { Text(\"a\") }"), "did you mean `gap`");
    wrong(&app("", "Row(align: center) { Text(\"a\") }"), "a case begins with a dot");
    wrong(&app("", "Row(align: .middle) { Text(\"a\") }"), "Align has no case `middle`.");
    wrong(&app("", "Icon(\"trash\", press: () => {})"), "so it needs a name");
    wrong(&app("state n = 1", "\"{n} things\""), "show it as text");
    // Syntax diagnostics
    wrong(&app("func f() -> Int { 1 }", t), "did you mean `fn`");
    wrong(&app("state a = 1 +", t), "Expected a value");
    wrong("app A {\n view { Text(\"a\") }\n", "never closed");
    wrong(&app("on key(k) { if k.name == \"ArrowLeft\" { } }", t), "No key is called \"ArrowLeft\".");
    wrong(&app("enum M { a, b }\nstate m: M = .a", "match m { .a => Text(\"a\") }"), "This doesn't handle .b.");
}

#[test]
fn it_tells_what_an_app_is_without_running_it() {
    let said = otalk_lang::facts::tell(&ok(HOURS, CHECKS));
    assert!(said.contains("notes: List<Text>. Draft entry notes"));
    assert!(said.contains("share: Int, for line hours.rate"));
    assert!(said.contains("hours.week.totals: share, total (line "));
}

/// Verifies `for line` tags on view sub-elements and forward references between setting `effect`
/// blocks.
#[test]
fn parts_say_what_they_are_for_and_settings_name_each_other() {
    let p = ok(
        "app Two {\n setting n: Int in 1...9 = 2 {\n  for line a\n  effect \"{n * each} in all\"\n }\n \
         setting each: Int in 1...9 = 3 { for line b }\n view {\n  Column(gap: 4) for line a {\n   Text(\"{n}\")\n   \
         Row(gap: each) for line b { Text(\"x\") }\n  }\n }\n}\n",
        "",
    );
    let lines = format!("{:?}", p.facts);
    assert!(lines.contains("\"a\"") && lines.contains("\"b\""), "{lines}");
    assert!(p.settings[0].effect.is_some());
    let keep = "keep best: List<Int> limit 3 = [1] \"The best\"";
    ok(&app(keep, "Text(\"{best.count}\")"), "");
}

#[test]
fn checks_only_see_what_a_person_sees() {
    let app = "app A { state n = 0\n action up() { n += 1 }\n fn double() -> Int { n * 2 }\n view { Button(\"Up\", press: () => up()) Text(\"{n}\", name: \"count\") } }";
    let bad = |checks: &str, says: &str| {
        let e = build(app, checks).expect_err(checks);
        assert!(e.contains(says), "{e}");
        assert!(e.contains("in the checks, line 1"), "{e}");
    };
    ok(&app.replace(") Text", ")\nText"), "check a1 \"x\" { click(\"Up\")\n expect screen.number(\"count\") == 1 }");
    let app = &app.replace(") Text", ")\nText");
    let bad = |c: &str, s: &str| {
        let _ = &bad;
        let e = build(app, c).expect_err(c);
        assert!(e.contains(s), "{e}");
        assert!(e.contains("in the checks, line "), "{e}");
    };
    bad("check a1 \"x\" { let m = n\n expect m == 0 }", "A check can't look inside the app at `n`.");
    bad("check a1 \"x\" { given n = double()\n expect one() == 0 } fn one() -> Int { 1 }", "tests nothing");
    bad("check a1 \"x\" { expect low() } fn low() -> Bool { double() == 0 }", "A check can't use the app's own `double`");
    bad("check a1 \"x\" { up2() } fn up2() { click(\"Up\") }", "can't fail");
    bad("check a1 \"x\" { expect [1].all(n => { click(\"Up\")\n screen.has(\"{n}\") }) }", "`click` can't be used in the middle");
    ok(
        app,
        "fn top(name: Text) -> Num { screen.number(name) ?? 0 }
        fn up_to(n: Int) { for i in 1...n { click(\"Up\") }\n expect screen.has(\"{n}\") }
        check a1 \"x\" { given n = double()\n up_to(3) }
        check a2 \"y\" { expect top(\"Up\") >= 0\n expect [\"Up\", \"count\"].all(n => screen.has(n))\n press(\"Ctrl+Z\") }",
    );
    bad("check a1 \"x\" { expect n == 0 }", "A check can't look inside the app at `n`.");
    bad("check a1 \"x\" { up()\n expect screen.has(\"1\") }", "A check can't");
    bad("check a1 \"x\" { expect double() == 0 }", "A check can't use the app's own `double`");
    bad("check a1 \"x\" { expect 1 == 1 }", "tests nothing");
    let e = build(app, "check a1 \"x\" { expect screen.number(\"count\") > 0 }").expect_err("it may be missing");
    assert!(e.contains("may be missing") && !e.contains("tests nothing"), "{e}");
    bad("check a1 \"x\" { click(\"Up\") }", "can't fail");
}

#[test]
fn lenses_are_made_of_known_steps() {
    let with = |steps: &str| {
        format!(
            "app J {{ needs Appointment read, add because \"To show your appointments to you\"\n view {{ for a in Appointment.all {{ Button(a.name, press: () => {{ add Appointment(name: \"x\", begins: a.begins, minutes: 5) }}) }} }} }}\n\
             kind Appointment {{ name: Text\n begins: Time\n minutes: Int }}\n\
             lens Appointment from Event {{ {steps} }}"
        )
    };
    let good = "name = title\n begins = start\n minutes = minutes(from: start, to: end) writes end\n repeat shown one by one";
    let p = ok(&with(good), "");
    assert!(p.lenses[0].one_by_one);
    assert_eq!(p.lenses[0].fields.len(), 3);
    wrong(&with("name = title\n begins = start"), "The lens doesn't say where minutes comes from.");
    wrong(&with("name = title.upper\n begins = start\n minutes = 5"), "isn't reversible");
    wrong(&with("name = title\n begins = start\n minutes = minutes(from: start, to: end)"), "Say which of the two changes");
    wrong(&with("name = titel\n begins = start\n minutes = 5"), "did you mean `title`");
    let fixed = with("name = title\n begins = start\n minutes = 5\n repeat shown one by one");
    wrong(&fixed, "would have no end");
    wrong(&with(good).replace(" repeat shown one by one", ""), "doesn't support that");
    wrong(&with(&format!("{good}\n hide title")), "which the lens hides");
}

/// Randomly deletes, duplicates, or swaps tokens to fuzz parser error recovery.
fn spoil(code: &str, seed: u64) -> String {
    let mut n = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut dice = |most: usize| {
        n ^= n << 13;
        n ^= n >> 7;
        n ^= n << 17;
        (n >> 11) as usize % most.max(1)
    };
    let mut out: Vec<char> = code.chars().collect();
    for _ in 0..1 + dice(3) {
        let from = dice(out.len());
        let to = (from + dice(40)).min(out.len());
        match dice(4) {
            0 => drop(out.drain(from..to)),
            1 => {
                let piece = out[from..to].to_vec();
                let at = dice(out.len());
                out.splice(at..at, piece);
            }
            2 => {
                let at = dice(out.len());
                out.splice(at..at, "{}()[]\"\\#.,?!=<>&|-+*/0 é\n".chars().skip(dice(24)).take(1 + dice(3)));
            }
            _ => {
                let other = dice(out.len());
                out.swap(from, other);
            }
        }
    }
    out.into_iter().collect()
}

#[test]
fn spoiled_code_never_crashes_it() {
    let mut fine = 0;
    for seed in 0..250 {
        let (app, checks) = (HOURS, CHECKS);
        let app = spoil(app, seed);
        match build(&app, checks) {
            Ok(_) => fine += 1,
            Err(e) => assert!(e.contains("line "), "{e}"),
        }
    }
    // Some mutations only change string literal text and remain valid.
    assert!(fine > 0, "{fine}");
}

#[test]
fn an_empty_list_takes_the_type_of_the_other_way() {
    let app = |body: &str| format!("app A {{ title \"A\"\n fn f(i: Int) -> Int? {{ if i > 2 {{ i }} else {{ none }} }}\n {body}\n view {{ Text(\"a\") }} }}");
    let ok = "fn g() -> List<Int> { [1, 3].flat_map(t => if let x = f(t) ?? f(t + 1) { [x] } else { [] }) }";
    compile(Inputs { app: &app(ok), checks: "", others: &[], trying: false }).expect("it fits");
    // A list containing `none` is not an empty list.
    let bad = "fn g() -> List<Int> { let l = [none]\n l }";
    assert!(compile(Inputs { app: &app(bad), checks: "", others: &[], trying: false }).is_err());
}

/// Verifies multi-file apps compile as one namespace and report diagnostics with virtual filenames.
#[test]
fn an_app_can_have_several_files() {
    let app = "app Two {\n    title \"Two\"\n    view { Text(says()) }\n}\n//// going-around.otalk\nstate n = 1\n\n/// What it says.\nfn says() -> Text { \"{n} {twice(n)}\" }\n//// twice.otalk\nfn twice(x: Int) -> Int { x * 2 }\nrecord Pair { a: Int, b: Int }\n";
    let checks = "check a \"Read it\" { expect screen.has(\"1 2\") }\n//// twice.checks.otalk\ncheck b \"Read it\" { expect screen.has(\"1 2\") }\n";
    let p = compile(Inputs { app, checks, others: &[], trying: false }).unwrap_or_else(|e| panic!("{}", e.show()));
    let f = p.funcs.iter().find(|f| &*f.name == "twice").expect("it is there");
    assert_eq!(p.place(f.at.start as usize), "line 1 of twice.otalk");
    let wrong = |a: &str, b: &str| {
        let (app, checks) = (app.replace(a, b), checks.replace(a, b));
        compile(Inputs { app: &app, checks: &checks, others: &[], trying: false }).expect_err("it is wrong").show()
    };
    let says = wrong("x * 2", "x * zwei");
    assert!(says.starts_with("in twice.otalk, line 1, column 31"), "{says}");
    assert!(wrong("says()) }", "say()) }").starts_with("in app.otalk, line 3"));
    let says = wrong("check b \"Read it\" { expect", "check b \"Read it\" { expects");
    assert!(says.starts_with("in twice.checks.otalk, line 1"), "{says}");
    assert!(wrong("state n = 1", "app Again { }").contains("it goes in `app.otalk`"));
    // Members placed after `app A { ... }` inside `app.otalk` itself remain invalid.
    let app = "app A { view { Text(\"\") } }\nstate n = 1";
    assert!(compile(Inputs { app, ..Inputs::default() }).expect_err("outside").show().contains("belongs inside"));
}

/// Verifies familiar cross-language syntax aliases and conveniences compile as expected.
#[test]
fn values_can_stand_together() {
    let app = r#"app A {
    state all: List<(Text, Num)> = [("a", 1), ("b", 2.5)]
    fn both(n: Int) -> (Int, Text)? { if n > 0 { (n, "{n}") } else { none } }
    fn where_is(i: Int) -> (Num, Num) { match i { 0 => (1, 2), _ => (1.5, 2) } }
    action go() {
        var (n, word) = both(2) ?? (0, "")
        n += 1
        let (_, y) = where_is(n)
        if var p = both(n) { p.0 = 7; all.add((p.1, y)) }
        match n { 0 => for i, a in all { all[i].1 = a.1 + 1 }, _ => while n > 0 { n -= 1 } }
        for (name, much) in all { if much > 2 { all.add((name, much / 2)) } }
        for i, (_, much) in all { if much > 2 && i > 0 { n += i } }
        for (i, w) in ["x", "y"] { if w == "x" { n += i } }
        match n { most => n = 0, few => n = 1, n if n > most => {}, _ => {} }
        all.add((word, all[0].1))
    }
    view { for p in all { Text("{p.0} {p.1}\r", press: go) } }
    let few = 3
    let most = few + 4
}"#;
    compile(Inputs { app, ..Inputs::default() }).unwrap_or_else(|e| panic!("{}", e.show()));
    let wrong = |a: &str, b: &str| {
        let app = app.replace(a, b);
        compile(Inputs { app: &app, ..Inputs::default() }).expect_err("it is wrong").show()
    };
    let says = wrong("all.add((word,", "all.add((3,");
    assert!(says.contains("This is an Int") || says.contains("(Int, Num)"), "{says}");
    assert!(wrong("p.1, y", "p.2, y").contains('2'));
}

/// Verifies state initializers evaluate in dependency order across declarations.
#[test]
fn the_order_of_values_makes_no_difference() {
    let app = "app A {\n    let all = names()\n    fn names() -> List<Text> { first.map(n => n.upper) }\n    let first = [\"a\"]\n    view { Text(all.join()) }\n}";
    let p = compile(Inputs { app, ..Inputs::default() }).unwrap_or_else(|e| panic!("{}", e.show()));
    let names: Vec<&str> = p.order.iter().map(|g| &*p.globals[*g as usize].name).filter(|n| n.len() < 6).collect();
    assert_eq!(names, ["first", "all"]);
    let round = app.replace("[\"a\"]", "all");
    let says = compile(Inputs { app: &round, ..Inputs::default() }).expect_err("called itself without end").show();
    assert!(says.contains("depends on `all` itself") || says.contains("depends on `first` itself"), "{says}");
}

/// Verifies local records can call mutating methods in pure functions and match arms can return.
#[test]
fn a_function_can_work_with_a_record_of_its_own() {
    let app = r#"app A {
    state n = 0
    fn count(all: List<Int>) -> Val {
        var c = Counter()
        for i in all { c.add(i) }
        let twice = all
            .map(i => i * 2)
            .sum
        .num(c.sum + twice)
    }
    view { Text(match count([1, 2]) { .num(n) => "{n}", .nothing => "" }) }
}
enum Val { nothing, num(n: Int) }
record Counter {
    sum: Int = 0
    action add(i: Int) { sum += i }
}"#;
    compile(Inputs { app, ..Inputs::default() }).unwrap_or_else(|e| panic!("{}", e.show()));
    let loud = app.replace("{ sum += i }", "{\n n += 1 }");
    let says = compile(Inputs { app: &loud, ..Inputs::default() }).expect_err("it changes the app").show();
    assert!(says.contains("changes more than the record"), "{says}");
}

/// Verifies optional-chained indexing (`?.`) and predicate-based `list.count`.
#[test]
fn what_may_be_missing_can_be_picked_from() {
    let app = r#"app A {
    state all: List<Friend> = []
    view {
        let ada = all.find(f => f.name == "Ada")
        let age: Int? = ada?.ages["now"]
        let first: Text = ada?.words[0].upper ?? "none"
        Text("{age ?? 0} {first} {all.count(f => f.ages.is_empty)} {all.count}")
    }
}
record Friend { name: Text, ages: Map<Text, Int> = [:], words: List<Text> = [] }"#;
    compile(Inputs { app, ..Inputs::default() }).unwrap_or_else(|e| panic!("{}", e.show()));
    let bare = app.replace("ada?.ages[\"now\"]", "ada[0]");
    let says = compile(Inputs { app: &bare, ..Inputs::default() }).expect_err("nothing was asked before").show();
    assert!(says.contains("may be missing"), "{says}");
}
