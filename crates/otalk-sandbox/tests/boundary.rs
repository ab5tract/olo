fn main() -> anyhow::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("sandbox-init") {
        return otalk_sandbox::worker();
    }
    process_boundary()?;
    scrolled_window()?;
    selected_files()
}

use anyhow::{Result, ensure};
use otalk_lang::{Inputs, Span};
use otalk_runtime::{Cause, Effect, Host, Limits};
use otalk_sandbox::Runtime;
use serde_json::json;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
struct Ledger {
    notices: Vec<String>,
    sources: Vec<Vec<Span>>,
    staged: Vec<String>,
    deny: bool,
    time: i64,
    interrupt: Option<Arc<AtomicBool>>,
}
struct Authority(Arc<Mutex<Ledger>>);
impl Host for Authority {
    fn isolated(&self) -> bool {
        true
    }
    fn clock(&mut self, ms: i64) {
        self.0.lock().unwrap().time = ms;
    }
    fn source(&mut self, stack: &[Span]) -> Result<(), String> {
        self.0.lock().unwrap().sources.push(stack.to_vec());
        Ok(())
    }
    fn effect(&mut self, e: Effect, _: &Cause) -> Result<(), String> {
        let mut state = self.0.lock().unwrap();
        if state.deny {
            return Err("Not permitted.".into());
        }
        if let Effect::Notice(text) = e {
            state.staged.push(text);
            if let Some(cancel) = state.interrupt.take() {
                cancel.store(true, Ordering::Release);
            }
        }
        Ok(())
    }
    fn commit(&mut self) -> Result<(), String> {
        let mut state = self.0.lock().unwrap();
        let notices = std::mem::take(&mut state.staged);
        state.notices.extend(notices);
        Ok(())
    }
    fn rollback(&mut self) {
        self.0.lock().unwrap().staged.clear();
    }
}

fn process_boundary() -> Result<()> {
    let app = r#"app Child {
        needs notices because "Tell me when the counter changes."
        state n = 0
        view {
            Button("Add", press: () => { n += 1
                notify("Added")
            })
            Button("Spin", press: () => { while true { n += 1 } })
            Text("{n}", name: "Count")
        }
    }"#;
    let checks = r#"check count "Add" {
        click("Add")
        wait(30ms)
        expect screen.text("Count") == "1"
    }
    check count "Wrong value" { expect screen.text("Count") == "7" }"#;
    let program = otalk_lang::compile(Inputs { app, checks, ..Default::default() }).map_err(|e| anyhow::anyhow!(e.show()))?;
    let program = Arc::new(program);
    let ledger = Arc::new(Mutex::new(Ledger::default()));
    let launch = || Runtime::launch(program.clone(), vec![], Box::new(Authority(ledger.clone())), 100, 1, "America/Los_Angeles");
    let mut r = launch()?;
    r.open()?;
    let view = r.render(640.0, 360.0)?;
    let add = view.nodes[0].callbacks["press"];
    let spin = view.nodes[1].callbacks["press"];
    r.invoke(add, &[])?;
    ensure!(ledger.lock().unwrap().notices == ["Added"]);
    ensure!(ledger.lock().unwrap().sources[0].len() >= 2);
    ledger.lock().unwrap().deny = true;
    ensure!(r.invoke(add, &[]).is_err());
    ledger.lock().unwrap().deny = false;
    r.set_limits(Limits { steps: 10_000, ..Default::default() });
    ensure!(r.invoke(spin, &[]).unwrap_err().limit);
    let shown = r.render(640.0, 360.0)?;
    ensure!(shown.nodes[2].text() == "1");
    ensure!(r.state()["n"] == json!(1));
    let mut second = launch()?;
    second.transfer_window(&r)?;
    let view2 = second.render(640.0, 360.0)?;
    ensure!(view2.revision != shown.revision);
    ensure!(second.invoke(shown.nodes[0].callbacks["press"], &[]).is_err());
    // Stop after the adapter has staged a notice and before the worker can commit it.
    let stop = Arc::new(AtomicBool::new(false));
    ledger.lock().unwrap().interrupt = Some(stop.clone());
    r.set_cancel(stop);
    ensure!(r.invoke(shown.nodes[0].callbacks["press"], &[]).is_err());
    ensure!(ledger.lock().unwrap().staged.is_empty());
    ensure!(ledger.lock().unwrap().notices == ["Added"]);
    r.stop();
    ensure!(r.render(640.0, 360.0).is_err());
    ensure!(second.render(640.0, 360.0)?.nodes[2].text() == "1");
    let mut test = launch()?;
    test.run_check(0)?;
    ensure!(ledger.lock().unwrap().time == 130);
    ensure!(test.take_trace().iter().any(|s| s.starts_with("expect at bytes ")));
    let failed = launch()?.run_check(1).unwrap_err();
    ensure!(failed.expected && failed.at.start > 0);
    Ok(())
}

struct Documents(Arc<Mutex<Vec<String>>>);

fn scrolled_window() -> Result<()> {
    let app = r#"app Grid {
        view { Table(rows:10000, columns:10000, id:"grid", cell: (r,c) => Text("{r}, {c}")) }
    }"#;
    let program = Arc::new(otalk_lang::compile(Inputs { app, ..Default::default() }).map_err(|e| anyhow::anyhow!(e.show()))?);
    let launch = || Runtime::launch(program.clone(), vec![], Box::new(Authority(Default::default())), 0, 2, "UTC");
    let mut old = launch()?;
    old.set_visible("grid", 700..702, 801..803);
    let before = old.render(360.0, 180.0)?;
    ensure!(before.walk().any(|node| node.text() == "700, 801"));
    let mut next = launch()?;
    next.transfer_window(&old)?;
    ensure!(next.render(360.0, 180.0)?.nodes == before.nodes, "The visible cells changed across a window transfer.");
    Ok(())
}

impl otalk_runtime::Files for Documents {
    fn choose_files(&mut self) -> Result<Vec<String>, String> {
        Ok(vec!["token/facts.txt".into()])
    }
    fn choose_place(&mut self, name: &str) -> Result<Option<String>, String> {
        Ok(Some(format!("write/{name}")))
    }
    fn read_text(&mut self, file: &str) -> Result<Option<String>, String> {
        if file != "token/facts.txt" {
            return Err("The selected file changed.".into());
        }
        Ok(Some("Three eiders".into()))
    }
    fn save_text(&mut self, text: &str, file: &str) -> Result<Option<String>, String> {
        if file != "write/draft.txt" {
            return Err("The destination changed.".into());
        }
        self.0.lock().unwrap().push(text.into());
        Ok(None)
    }
}

fn selected_files() -> Result<()> {
    let app = r#"app Documents {
        state body = ""
        state opened: File? = none
        on drop(files) {
            if let file = files.first { start load(file) }
        }
        task load(file: File) {
            body = read_text(file) ?? ""
            opened = file
        }
        task save() {
            if let to = choose_place("draft.txt") {
                if let failure = save_text(body,to:to) { body = failure }
            }
        }
        view {
            Button("Open", press: () => choose_files())
            Button("Save", press: () => {start save()})
            Text(body)
        }
    }"#;
    let program = otalk_lang::compile(Inputs { app, ..Default::default() }).map_err(|e| anyhow::anyhow!(e.show()))?;
    let mut r = Runtime::launch(Arc::new(program), vec![], Box::new(Authority(Default::default())), 0, 2, "UTC")?;
    let written = Arc::new(Mutex::new(vec![]));
    r.set_files(Box::new(Documents(written.clone())));
    r.open()?;
    let view = r.render(550.0, 360.0)?;
    r.invoke(view.nodes[0].callbacks["press"], &[])?;
    r.advance(0)?;
    let view = r.render(550.0, 360.0)?;
    ensure!(view.nodes[2].text() == "Three eiders");
    ensure!(r.state()["opened"].is_null());
    ensure!(!r.state().to_string().contains("token/"));
    r.invoke(view.nodes[1].callbacks["press"], &[])?;
    r.advance(0)?;
    ensure!(*written.lock().unwrap() == ["Three eiders"]);
    Ok(())
}
