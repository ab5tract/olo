//! A request stays in the local editor until the user chooses Ask. The
//! reply names a checked draft. It never supplies an executable command.

use anyhow::{Context as _, Result, ensure};
use olo_kit::{
    Child, Cx, Element, Menu, ParentElement as _, Proxy, Styled as _, div, style,
    widgets::{Button, StringView},
};
use otalk_tools::{Operation, Request, Response, VERSION};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use super::{Author, Kind, Msg, describe, preview, request_id};
use crate::{
    ChangeRequest, HubEvent, TrustedHost,
    editor::{Edited, Page},
};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Question {
    request: ChangeRequest,
    sent: bool,
}

pub(crate) struct Actions {
    pub(crate) host: Arc<dyn TrustedHost>,
    pub(crate) hub: Proxy,
}

struct Screen {
    name: String,
    draft: String,
    host: Arc<dyn TrustedHost>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        if !self.name.is_empty() {
            let (name, host) = (std::mem::take(&mut self.name), self.host.clone());
            olo_kit::app_kit::pool::run(move || {
                let _ = host.stop_preview(&name);
            })
            .detach();
        }
    }
}

enum Answer {
    Unsent(String),
    Pending,
    Reply { draft: String, description: String, valid: bool },
    Screen(Screen),
    Stopped,
    Applied(Box<Response>),
}

pub(crate) struct Finish {
    id: String,
    result: Result<Answer, String>,
}

#[derive(Default, PartialEq)]
enum Mode {
    #[default]
    Hidden,
    Editing,
    Waiting,
    Reply,
}

pub(super) struct Changes {
    actions: Option<Actions>,
    pub(super) page: Child<Page>,
    mode: Mode,
    answer: Option<String>,
    screen: Option<Screen>,
    running: Option<Arc<AtomicBool>>,
}

impl Changes {
    pub(super) fn new(actions: Option<Actions>, cx: &mut Cx<Author>) -> Self {
        let page = cx.new_view(|_| Page::new(String::new(), style::PLAIN_SIZE, false, true).named("Requested change"));
        cx.subscribe(&page, |a: &mut Author, _: &Edited, cx| {
            if let Some(question) = &mut a.work.question
                && !question.sent
            {
                let text = a.changes.page.read(cx).text();
                if question.request.text != text {
                    question.request.id = request_id();
                    question.request.text = text.to_owned();
                }
                a.status = "Unsent request".into();
                a.schedule_save(cx);
                cx.invalidate();
            }
        });
        Self { actions, page, mode: Mode::Hidden, answer: None, screen: None, running: None }
    }
    pub(super) fn active(&self) -> bool {
        self.mode != Mode::Hidden
    }
    pub(super) fn editing(&self) -> bool {
        self.mode == Mode::Editing
    }
    pub(super) fn hide(&mut self) {
        self.mode = Mode::Hidden;
        self.answer = None;
    }
    pub(super) fn retire_preview(&mut self) {
        self.screen = None;
    }
    pub(super) fn cancel(&mut self) -> bool {
        if let Some(cancel) = &self.running {
            cancel.store(true, Ordering::Relaxed);
            return true;
        }
        false
    }
}

impl Author {
    fn can_ask(&self) -> bool {
        self.changes.actions.is_some() && self.work.base.is_some() && !self.dirty() && !self.manager.pending() && self.request.is_none()
    }

    fn compare_target(&self) -> Option<&str> {
        if self.changes.active() {
            self.changes.answer.as_deref()
        } else if self.valid {
            self.draft.as_deref()
        } else {
            None
        }
    }

    pub(super) fn retire_stale_preview(&mut self) {
        if self.changes.screen.as_ref().is_some_and(|s| Some(s.draft.as_str()) != self.compare_target()) {
            self.changes.retire_preview();
        }
    }

    pub(super) fn change_menu(&self) -> Option<Menu> {
        self.changes.actions.as_ref()?;
        let can_ask = self.can_ask();
        let screen = self.changes.screen.is_some();
        let caption = if self.work.question.is_some() { "Resume Request…" } else { "Ask for a Change…" };
        Some(
            Menu::new("Change")
                .item(caption, "ask-change")
                .enabled(can_ask && !self.changes.active())
                .item("Check for Reply", "check-reply")
                .enabled(can_ask && self.work.question.as_ref().is_some_and(|q| q.sent))
                .item("Defer", "defer-change")
                .enabled(self.request.is_none() && self.changes.active())
                .separator()
                .item("Compare Windows", "compare-windows")
                .enabled(!screen && self.request.is_none() && self.compare_target().is_some())
                .item("Stop Preview", "stop-preview")
                .enabled(screen && self.request.is_none())
                .separator()
                .item("Review Access…", "review-access"),
        )
    }

    fn edit_question(&mut self, cx: &mut Cx<Self>) {
        let Some(base) = self.work.base.clone() else { return };
        let rule = (self.tab == 1).then(|| self.rules.get(self.choose[1]).cloned()).flatten();
        let question = self.work.question.get_or_insert_with(|| Question { request: ChangeRequest { id: request_id(), base: base.clone(), rule, text: String::new() }, sent: false });
        if question.request.base != base {
            question.request.base = base;
            question.request.id = request_id();
            question.sent = false;
            self.status = "Review the new revision before asking again.".into();
        } else {
            self.status = "Unsent request".into();
        }
        self.changes.mode = Mode::Editing;
        self.changes.retire_preview();
        self.tab = 3;
        self.changes.page.update(cx, |page, cx| {
            page.set(&question.request.text, style::PLAIN_SIZE, true, cx);
            page.labels("Requested change", "Describe what should change and how to check it.", cx);
        });
        self.changes.page.focus(cx);
        cx.invalidate();
    }

    fn trusted_job(&mut self, status: &str, cx: &mut Cx<Self>, job: impl FnOnce(String, Arc<AtomicBool>) -> Result<Answer> + Send + 'static) {
        let id = request_id();
        self.request = Some(id.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.changes.running = Some(cancel.clone());
        self.status = status.into();
        cx.work(
            move || {
                let result = job(id.clone(), cancel).map_err(|e| e.to_string());
                Finish { id, result }
            },
            Msg::Host,
        );
        cx.invalidate();
    }

    fn check_reply(&mut self, host: Arc<dyn TrustedHost>, cx: &mut Cx<Self>) -> bool {
        let Some(question) = self.work.question.as_mut() else {
            return false;
        };
        if question.request.text.trim().is_empty() || question.request.text.len() > 16 * 1024 {
            self.status = "Write a request of up to 16 KiB.".into();
            cx.invalidate();
            return true;
        }
        let sent = question.sent;
        let request = question.request.clone();
        if request.base != self.work.base.as_deref().unwrap_or_default() {
            self.edit_question(cx);
            return true;
        }
        self.keep(cx);
        self.changes.mode = Mode::Waiting;
        self.changes.answer = None;
        self.tab = 3;
        self.results = request.text.clone();
        self.refresh(cx);
        let app = self.work.app.clone();
        let client = self.client.clone();
        self.trusted_job(if sent { "Checking for a reply…" } else { "Saving the request…" }, cx, move |id, cancel| {
            let draft = match host.ask(&request) {
                Ok(None) => return Ok(Answer::Pending),
                Ok(Some(draft)) => draft,
                Err(error) if !sent => return Ok(Answer::Unsent(error.to_string())),
                Err(error) => return Err(error),
            };
            ensure!(!cancel.load(Ordering::Relaxed), "Check cancelled.");
            let result = client.describe_draft(&app, &draft, &request.base)?;
            let mut description = format!("{}\n\n{}", request.text, describe(&result));
            let mut valid = result["valid"] == true;
            if valid && !cancel.load(Ordering::Relaxed) {
                let response = client.request(Request {
                    version: VERSION,
                    id,
                    app,
                    window: None,
                    base: Some(request.base),
                    operation: Operation::Preview { draft: Some(draft.clone()), fixture: Default::default(), steps: vec![] },
                });
                if let Some(issue) = response.error {
                    valid = false;
                    description.push_str(&format!("\n\n{}", issue.message));
                } else {
                    description.push_str(&format!("\n\n{}", preview(&response.result)));
                }
            }
            ensure!(!cancel.load(Ordering::Relaxed), "Check cancelled.");
            Ok(Answer::Reply { draft, description, valid })
        });
        true
    }

    pub(super) fn change_command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        let Some(actions) = &self.changes.actions else { return false };
        if command == "review-access" {
            actions.hub.send(HubEvent::Author("otalk-access".into()));
            return true;
        }
        if self.request.is_some() {
            return false;
        }
        let host = actions.host.clone();
        match command {
            "ask-change" if self.can_ask() && !self.changes.active() => {
                if self.work.question.as_ref().is_some_and(|q| q.sent) {
                    return self.check_reply(host, cx);
                }
                self.edit_question(cx);
            }
            "send-request" if self.can_ask() && self.changes.editing() => return self.check_reply(host, cx),
            "check-reply" if self.can_ask() && self.work.question.as_ref().is_some_and(|q| q.sent) => return self.check_reply(host, cx),
            "defer-change" if self.changes.active() => {
                self.changes.hide();
                self.changes.screen = None;
                let empty = self.work.question.as_ref().is_some_and(|q| !q.sent && q.request.text.trim().is_empty());
                if empty {
                    self.work.question = None;
                }
                self.keep(cx);
                self.results.clear();
                self.tab = 1;
                self.status = if empty { "Request cleared." } else { "Request saved." }.into();
                self.refresh(cx);
            }
            "accept-change" if self.changes.mode == Mode::Reply && self.can_ask() => {
                let Some(draft) = self.changes.answer.clone() else { return false };
                let Some(question) = self.work.question.clone().filter(|q| q.sent) else { return false };
                let app = self.work.app.clone();
                let client = self.client.clone();
                self.trusted_job("Applying the reply…", cx, move |id, cancel| {
                    let current = host.ask(&question.request)?.context("The reply is no longer available.")?;
                    ensure!(draft == current, "The reply changed. Check it again.");
                    ensure!(!cancel.load(Ordering::Relaxed), "Apply cancelled.");
                    let response = client.request(Request { version: VERSION, app, id, window: None, base: Some(question.request.base), operation: Operation::Apply { draft } });
                    Ok(Answer::Applied(Box::new(response)))
                });
            }
            "compare-windows" if self.changes.screen.is_none() => {
                let Some(draft) = self.compare_target().map(str::to_owned) else { return false };
                self.trusted_job("Opening the preview windows…", cx, move |_, cancel| {
                    let screen = Screen { name: host.compare(&draft)?, draft, host };
                    ensure!(!cancel.load(Ordering::Relaxed), "Preview cancelled.");
                    Ok(Answer::Screen(screen))
                });
            }
            "stop-preview" => {
                let Some(mut screen) = self.changes.screen.take() else { return false };
                self.trusted_job("Closing the preview…", cx, move |_, _| {
                    host.stop_preview(&screen.name)?;
                    screen.name.clear();
                    Ok(Answer::Stopped)
                });
            }
            _ => return false,
        }
        true
    }

    pub(super) fn finished(&mut self, finish: Finish, cx: &mut Cx<Self>) {
        if self.request.as_deref() != Some(&finish.id) {
            return;
        }
        let cancelled = self.changes.running.take().is_some_and(|flag| flag.load(Ordering::Relaxed));
        if self.changes.mode == Mode::Waiting
            && !matches!(&finish.result, Ok(Answer::Unsent(_)))
            && let Some(question) = &mut self.work.question
            && !question.sent
        {
            question.sent = true;
            self.keep(cx);
        }
        match finish.result {
            Ok(Answer::Applied(response)) => {
                if response.error.is_none() {
                    self.work.question = None;
                    self.changes.hide();
                    self.changes.screen = None;
                }
                self.done(Kind::Apply, self.generation, *response, None, cx);
                return;
            }
            Ok(Answer::Screen(screen)) if !cancelled && self.compare_target() == Some(screen.draft.as_str()) => {
                self.status = "Preview open".into();
                self.changes.screen = Some(screen);
                self.tab = 3;
            }
            Ok(Answer::Screen(_)) => self.status = "Preview cancelled.".into(),
            Ok(Answer::Stopped) => self.status = "Preview closed.".into(),
            Ok(Answer::Unsent(error)) => {
                self.edit_question(cx);
                self.status = format!("Request not saved. {error}");
            }
            Ok(Answer::Pending) => {
                self.changes.mode = Mode::Waiting;
                self.status = "Waiting for a reply".into();
                let question = self.work.question.as_ref().unwrap();
                self.results = format!("{}\n\nThis request is saved locally. An agent can read it from this app’s pending requests.", question.request.text);
            }
            Ok(Answer::Reply { draft, description, valid }) => {
                self.changes.mode = Mode::Reply;
                self.changes.answer = valid.then_some(draft);
                self.results = description;
                self.status = if valid { "Review the reply." } else { "Checks failed." }.into();
            }
            Err(error) => {
                self.status = "Review the results.".into();
                self.results = error;
                self.tab = 3;
            }
        }
        self.request = None;
        self.refresh(cx);
    }

    pub(super) fn change_description(&self) -> String {
        if let Some(screen) = &self.changes.screen { format!("Preview screen “{}”\nThe two windows use sample records.\n\n{}", screen.name, self.results) } else { self.results.clone() }
    }

    pub(super) fn change_heading(&self) -> Element {
        let title = self.work.question.as_ref().and_then(|q| q.request.rule.as_ref()).map_or_else(|| "Ask for a change".into(), |rule| format!("Request for {rule}"));
        div().flex_shrink_0().child(StringView::new(title).cut(true))
    }

    pub(super) fn change_footer(&self, mut footer: Element, width: f32, cx: &mut Cx<Self>) -> Element {
        let button = |name: &'static str, command: &'static str| Button::new(name).on_click(cx.msg_with(move |_| Msg::Command(command)));
        if self.changes.mode == Mode::Reply && width >= 485. && self.changes.answer.is_some() {
            footer = if self.changes.screen.is_some() { footer.child(button("Stop Preview", "stop-preview")) } else { footer.child(button("Compare", "compare-windows")) };
        }
        footer = footer.child(button("Defer", "defer-change"));
        match self.changes.mode {
            Mode::Editing => footer.child(button("Ask", "send-request")),
            Mode::Reply if self.changes.answer.is_some() => footer.child(button("Accept", "accept-change")),
            _ => footer.child(button("Check for Reply", "check-reply")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Permission;
    use olo_kit::{
        TextInputEvent, View as _,
        lint::{self, Lint},
    };
    use otalk_package::{Package, Proof, Registry};
    use otalk_tools::{Client, requests};
    use serde_json::json;
    use std::sync::mpsc;

    struct Local {
        registry: Registry,
        changes: mpsc::Sender<String>,
    }

    impl TrustedHost for Local {
        fn compare(&self, draft: &str) -> Result<String> {
            self.changes.send(draft.into())?;
            Ok("preview-one".into())
        }

        fn stop_preview(&self, screen: &str) -> Result<()> {
            self.changes.send(screen.into())?;
            Ok(())
        }

        fn permissions(&self) -> Result<Vec<Permission>> {
            Ok(vec![Permission { label: "Read entries".into(), operation: "selected".into() }])
        }

        fn review(&self, operation: &str, revoke: bool) -> Result<()> {
            self.changes.send(format!("Confirm {operation} {revoke}"))?;
            Ok(())
        }

        fn ask(&self, request: &ChangeRequest) -> Result<Option<String>> {
            requests::ask(&self.registry, "counter", &request.id, &request.base, request.rule.as_deref(), &request.text)
        }
    }

    #[test]
    fn editing_a_draft_retires_its_comparison_before_another_can_open() -> Result<()> {
        let _lint = Lint::new();
        let root = tempfile::tempdir()?;
        let registry = Registry::new(root.path());
        let package = Package::create("counter", "Counter", "local")?;
        let source = String::from_utf8(package.files["app.otalk"].clone())?;
        otalk_tools::activate(&registry, &registry.propose(package)?, "install")?;
        let (send, observe) = mpsc::channel();
        let host = Arc::new(Local { registry, changes: send });
        let actions = Actions { host: host.clone(), hub: Proxy::new(|_| {}) };
        let editor = super::super::open(root.path(), "counter", "Counter", "otalk-source", None, Some(actions));
        let wait = || lint::until_drawn(&editor, "the checked draft", |a, _| a.request.is_none());
        let command = |key: &'static str| lint::drawn(&editor, move |cx| cx.update_main_view(|a: &mut Author, cx| a.command(key, cx)).unwrap());
        let edit = |note: &str| {
            let text = format!("{source}\n// {note}\n");
            lint::drawn(&editor, move |cx| {
                cx.update_main_view(|a: &mut Author, cx| {
                    a.work.files.insert("app.otalk".into(), text);
                    a.changed(cx);
                    assert!(a.changes.screen.is_none());
                    assert!(!a.change_description().contains("Preview screen"));
                })
                .unwrap()
            })
        };
        wait();
        edit("First");
        assert!(command("check"));
        wait();
        assert!(command("compare-windows"));
        wait();
        let first = observe.try_recv()?;
        edit("Second");
        assert_eq!(observe.recv_timeout(std::time::Duration::from_secs(5))?, "preview-one");
        assert!(command("check"));
        wait();
        // A reply that arrives after the edit must not claim the second draft.
        lint::drawn(&editor, move |cx| {
            cx.update_main_view(|a: &mut Author, cx| {
                assert_ne!(a.compare_target(), Some(first.as_str()));
                let screen = Screen { name: "late".into(), draft: first, host };
                a.request = Some("late".into());
                a.finished(Finish { id: "late".into(), result: Ok(Answer::Screen(screen)) }, cx);
                assert!(a.changes.screen.is_none());
            })
            .unwrap()
        });
        assert_eq!(observe.recv_timeout(std::time::Duration::from_secs(5))?, "late");
        assert!(command("compare-windows"));
        wait();
        assert!(!observe.try_recv()?.is_empty());
        assert!(command("stop-preview"));
        wait();
        editor.close();
        Ok(())
    }

    #[test]
    fn a_failed_first_save_can_be_deferred_edited_and_sent() -> Result<()> {
        let _lint = Lint::new();
        let root = tempfile::tempdir()?;
        let registry = Registry::new(root.path());
        otalk_tools::activate(&registry, &registry.propose(Package::create("counter", "Counter", "local")?)?, "install")?;
        let blocked = registry.active_path("counter")?.with_file_name("questions");
        std::fs::write(&blocked, "Unavailable")?;
        let (send, _observe) = mpsc::channel();
        let host = Arc::new(Local { registry: registry.clone(), changes: send });
        let actions = Actions { host, hub: Proxy::new(|_| {}) };
        let editor = super::super::open(root.path(), "counter", "Counter", "otalk-rules", None, Some(actions));
        let wait = || lint::until_drawn(&editor, "the request editor", |a, _| a.request.is_none());
        let command = |key: &'static str| lint::drawn(&editor, move |cx| cx.update_main_view(|a: &mut Author, cx| a.command(key, cx)).unwrap());
        wait();
        assert!(command("ask-change"));
        lint::drawn(&editor, |cx| cx.headless_text_input(TextInputEvent::Insert("First wording".into())));
        lint::until_drawn(&editor, "the first wording", |a, _| a.work.question.as_ref().is_some_and(|q| q.request.text == "First wording"));
        assert!(command("send-request"));
        wait();
        lint::drawn(&editor, |cx| {
            cx.update_main_view(|a: &mut Author, _| {
                assert!(a.changes.editing() && !a.work.question.as_ref().unwrap().sent);
                assert!(a.status.contains("not saved"), "{}", a.status);
            })
            .unwrap()
        });
        assert!(command("defer-change"));
        assert!(command("ask-change"));
        assert!(command("select-all"));
        lint::drawn(&editor, |cx| cx.headless_text_input(TextInputEvent::Insert("Show the next count.".into())));
        lint::until_drawn(&editor, "the amended wording", |a, _| a.work.question.as_ref().is_some_and(|q| q.request.text == "Show the next count."));
        std::fs::remove_file(blocked)?;
        assert!(command("send-request"));
        wait();
        let pending = requests::pending(&registry, "counter")?;
        assert_eq!(pending["requests"].as_array().unwrap().len(), 1);
        assert_eq!(pending["requests"][0]["text"], "Show the next count.");
        editor.close();
        Ok(())
    }

    #[test]
    fn a_permission_review_always_goes_through_the_host() -> Result<()> {
        use crate::permissions;
        let _lint = Lint::new();
        let root = tempfile::tempdir()?;
        let (send, observe) = mpsc::channel();
        let host = Arc::new(Local { registry: Registry::new(root.path()), changes: send });
        let access = permissions::open("Counter", host);
        let wait = || lint::until_drawn(&access, "the available review actions", |w, _| w.available());
        wait();
        assert!(observe.try_recv().is_err());
        assert!(!lint::nodes(&access).iter().any(|n| n.value.as_deref() == Some("selected")));
        for revoke in [true, false] {
            access.messenger().send(permissions::Msg::Confirm(revoke));
            assert_eq!(observe.recv_timeout(std::time::Duration::from_secs(5))?, format!("Confirm selected {revoke}"));
            wait();
        }
        access.close();
        Ok(())
    }

    #[test]
    fn a_local_answer_requires_explicit_acceptance_after_preview_and_defer() -> Result<()> {
        let _lint = Lint::new();
        let root = tempfile::tempdir()?;
        let registry = Registry::new(root.path());
        let receipt = registry.activate(&registry.propose(Package::create("counter", "Counter", "local")?)?, "test", |effective| Ok(Proof::new(&effective.compile(&[])?)))?;
        let (send, observe) = mpsc::channel();
        let host = Arc::new(Local { registry: registry.clone(), changes: send });
        let actions = || Some(Actions { host: host.clone(), hub: Proxy::new(|_| {}) });
        let editor = super::super::open(root.path(), "counter", "Counter", "otalk-rules", None, actions());
        let wait = |w: &olo_kit::WindowHandle<Author>| lint::until_drawn(w, "the local editor", |a, _| a.request.is_none());
        let command = |w: &olo_kit::WindowHandle<Author>, key: &'static str| lint::drawn(w, move |cx| cx.update_main_view(|a: &mut Author, cx| a.command(key, cx)).unwrap());
        let details = |w: &olo_kit::WindowHandle<Author>| lint::drawn(w, |cx| cx.update_main_view(|a: &mut Author, _| a.results.clone()).unwrap());
        wait(&editor);
        assert!(command(&editor, "ask-change"));
        lint::drawn(&editor, |cx| cx.headless_text_input(TextInputEvent::Insert("Explain each press.".into())));
        lint::until_drawn(&editor, "an unsent request", |a, _| a.work.question.as_ref().is_some_and(|q| q.request.text == "Explain each press."));
        assert_eq!(requests::pending(&registry, "counter")?["requests"], json!([]));
        assert!(command(&editor, "send-request"));
        wait(&editor);
        let pending = requests::pending(&registry, "counter")?;
        let request = &pending["requests"][0];
        assert_eq!(request["text"], "Explain each press.");
        assert!(request["rule"].is_string());
        assert!(!command(&editor, "accept-change"));
        let guide = otalk_tools::guide("start");
        let hint = guide.split_once("```otalk\n").unwrap().1.split_once("```").unwrap().0.replace("$app", "counter");
        let agent = Client::new(root.path());
        let response: Response = serde_json::from_str(
            &agent.json(
                &json!({"version":1,"id":"hint","app":"counter","base":receipt.revision,"op":"batch",
            "edits":[{"edit":"write","path":"layers/hint.otalk","text":hint}],
            "expect":[{"rule":"countHint","name":"Read the hint","assertion":"screen.has(\"Each press adds one.\")"}]})
                .to_string(),
            ),
        )?;
        assert!(response.ok && response.result["valid"] == true, "{response:?}");
        let draft = response.result["draft"].as_str().unwrap();
        let reply = agent.request(Request {
            version: VERSION,
            id: "reply".into(),
            app: "counter".into(),
            window: None,
            base: Some(receipt.revision.clone()),
            operation: Operation::Reply { request: request["id"].as_str().unwrap().into(), draft: draft.into() },
        });
        assert!(reply.ok, "{reply:?}");
        assert!(command(&editor, "check-reply"));
        wait(&editor);
        let display = details(&editor);
        assert!(display.contains("Installed") && display.contains("Each press adds one."), "{display}");
        assert!(command(&editor, "compare-windows"));
        wait(&editor);
        assert_eq!(observe.try_recv()?, draft);
        assert!(command(&editor, "stop-preview"));
        wait(&editor);
        assert_eq!(observe.try_recv()?, "preview-one");
        assert!(command(&editor, "defer-change"));
        olo_kit::store::flush();
        editor.close();
        assert_eq!(registry.status("counter")?.revision, receipt.revision);
        let reopened = super::super::open(root.path(), "counter", "Counter", "otalk-source", None, actions());
        wait(&reopened);
        assert!(command(&reopened, "ask-change"));
        wait(&reopened);
        assert_eq!(details(&reopened), display);
        assert!(command(&reopened, "accept-change"));
        wait(&reopened);
        assert_ne!(registry.status("counter")?.revision, receipt.revision, "{}", details(&reopened));
        reopened.close();
        Ok(())
    }
}
