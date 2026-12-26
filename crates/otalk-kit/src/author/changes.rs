//! Ask saves a local question. Choosing an agent also opens Rex, where
//! the person reviews the prompt before putting it in a terminal.

use anyhow::{Context as _, Result, ensure};
use olo_kit::{
    Child, Cx, Element, InteractiveElement as _, KeyDownEvent, Menu, ParentElement as _, Proxy, Styled as _, div, metrics as m, px, style,
    widgets::{Button, RadioButton, StringView},
};
use otalk_tools::{Operation, Request, Response, VERSION};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use super::{Author, Kind, Msg, describe, preview_lines, preview_text, request_id};
use crate::{
    ChangeRequest, HubEvent, TrustedHost,
    editor::{Edited, Page},
};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Question {
    request: ChangeRequest,
    #[serde(rename = "sent")]
    saved: bool,
    #[serde(default)]
    local: bool,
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
    Picker(Result<(), String>),
    CompareFailed(String),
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
    pub(super) open_after_load: bool,
    original: Option<Question>,
    mode: Mode,
    answer: Option<String>,
    compared: bool,
    screen: Option<Screen>,
    running: Option<Arc<AtomicBool>>,
}

impl Changes {
    pub(super) fn new(actions: Option<Actions>, open_after_load: bool, cx: &mut Cx<Author>) -> Self {
        let page = cx.new_view(|_| Page::new(String::new(), style::PLAIN_SIZE, false, true).named("Requested change"));
        cx.subscribe(&page, |a: &mut Author, _: &Edited, cx| {
            if a.changes.editing()
                && let Some(question) = &mut a.work.question
                && !question.saved
            {
                let text = a.changes.page.read(cx).text();
                if question.request.text != text {
                    question.request.id = request_id();
                    question.request.text = text.to_owned();
                }
                a.status.clear();
                a.schedule_save(cx);
                cx.invalidate();
            }
        });
        Self { actions, page, open_after_load, original: None, mode: Mode::Hidden, answer: None, compared: false, screen: None, running: None }
    }
    pub(super) fn active(&self) -> bool {
        self.mode != Mode::Hidden
    }
    pub(super) fn editing(&self) -> bool {
        self.mode == Mode::Editing
    }
    pub(super) fn hide(&mut self) {
        self.mode = Mode::Hidden;
        self.original = None;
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

// Keep the comparison above the detailed report even when a sample
// window has dozens of controls or the request spans several pages.
fn comparison(question: &str, draft: &serde_json::Value, rendered: &serde_json::Value) -> String {
    let short = |s: &str| {
        let first = s.lines().next().unwrap_or_default();
        let end = first.char_indices().nth(40).map_or(first.len(), |(i, _)| i);
        if end < s.len() { format!("{}…", &first[..end]) } else { first.to_owned() }
    };
    let plan = &draft["summary"]["layers_plan"];
    let layers = |k: &str| {
        let names = super::items(&plan[k]).filter_map(serde_json::Value::as_str).collect::<Vec<_>>();
        if names.is_empty() { "Base app".to_owned() } else { short(&names.join(", ")) }
    };
    let lines = preview_lines(rendered);
    let [before, after] = lines.each_ref().map(|side| side.as_deref().unwrap_or_default());
    let (old, new) = if plan["before"] != plan["after"] {
        (layers("before"), layers("after"))
    } else if before != after {
        let at = before.iter().zip(after).take_while(|(a, b)| a == b).count();
        (before.get(at).map_or_else(|| "Absent".into(), |s| short(s)), after.get(at).map_or_else(|| "Removed".into(), |s| short(s)))
    } else {
        ("Current app".into(), "Same sample summary".into())
    };
    let first = short(question);
    let full = if first == question { String::new() } else { format!("\n\n{question}") };
    format!("{first}\n\nInstalled    {old}\nProposed    {new}{full}\n\n{}\n\n{}", preview_text(&lines), describe(draft))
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
                .item("Edit as New Request…", "revise-request")
                .enabled(can_ask && !self.changes.editing() && self.work.question.as_ref().is_some_and(|q| q.saved))
                .item("Check for Reply", "check-reply")
                .enabled(can_ask && self.work.question.as_ref().is_some_and(|q| q.saved))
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
        let question = self.work.question.get_or_insert_with(|| Question { request: ChangeRequest { id: request_id(), base: base.clone(), rule, text: String::new() }, saved: false, local: false });
        if question.request.base != base {
            question.request.base = base;
            question.request.id = request_id();
            question.saved = false;
            self.status = "The app changed since you asked. Review your request before asking again.".into();
        } else {
            self.status.clear();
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

    fn check_reply(&mut self, host: Arc<dyn TrustedHost>, choose: bool, cx: &mut Cx<Self>) -> bool {
        let Some(question) = self.work.question.as_mut() else {
            return false;
        };
        if question.request.text.trim().is_empty() || question.request.text.len() > 16 * 1024 {
            self.status = "Write a request of up to 16 KiB.".into();
            cx.invalidate();
            return true;
        }
        let saved = question.saved;
        let request = question.request.clone();
        if request.base != self.work.base.as_deref().unwrap_or_default() {
            self.edit_question(cx);
            return true;
        }
        // Reopening during the worker call must retry this same question,
        // even if Rex never opens. Only a failed local save permits edits.
        question.saved = true;
        self.keep(cx);
        self.changes.mode = Mode::Waiting;
        self.changes.answer = None;
        self.changes.compared = false;
        self.tab = 3;
        self.results = request.text.clone();
        self.refresh(cx);
        let app = self.work.app.clone();
        let client = self.client.clone();
        let status = if choose {
            "Opening Rex…"
        } else if saved {
            "Checking for a reply…"
        } else {
            "Saving the request…"
        };
        self.trusted_job(status, cx, move |id, cancel| {
            let draft = match host.ask(&request) {
                Ok(None) if choose && !cancel.load(Ordering::Acquire) => return Ok(Answer::Picker(host.choose_agent(&request, &cancel).map_err(|e| e.to_string()))),
                Ok(None) => return Ok(Answer::Pending),
                Ok(Some(draft)) => draft,
                Err(error) if !saved => return Ok(Answer::Unsent(error.to_string())),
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
                    description = comparison(&request.text, &result, &response.result);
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
            if command == "ask-change" && !self.changes.active() {
                self.changes.open_after_load = true;
                return true;
            }
            return false;
        }
        let host = actions.host.clone();
        match command {
            "ask-change" if self.changes.editing() => self.changes.page.focus(cx),
            "revise-request" if self.can_ask() && !self.changes.editing() => {
                let Some(question) = self.work.question.as_mut().filter(|q| q.saved) else { return false };
                self.changes.original = Some(question.clone());
                question.saved = false;
                question.request.id = request_id();
                self.changes.answer = None;
                self.changes.compared = false;
                self.edit_question(cx);
                self.keep(cx);
            }
            "ask-change" if self.can_ask() => {
                self.changes.original = self.work.question.clone();
                if self.work.question.as_ref().is_some_and(|q| q.saved) {
                    return self.check_reply(host, false, cx);
                }
                self.edit_question(cx);
            }
            "ask-change" => {
                self.status = "Finish the current edit before asking for a change.".into();
                cx.invalidate();
            }
            "ask-rex" | "ask-local" if self.changes.editing() => {
                if let Some(question) = self.work.question.as_mut() {
                    question.local = command == "ask-local";
                    self.schedule_save(cx);
                }
            }
            "send-request" if self.can_ask() && self.changes.editing() => return self.check_reply(host, false, cx),
            "choose-agent" if self.can_ask() && (self.changes.mode == Mode::Waiting || self.changes.editing() && self.work.question.as_ref().is_some_and(|q| !q.local)) => {
                return self.check_reply(host, true, cx);
            }
            "check-reply" if self.can_ask() && self.work.question.as_ref().is_some_and(|q| q.saved) => return self.check_reply(host, false, cx),
            "defer-change" | "cancel-change" if self.changes.active() => {
                let cancelled = command == "cancel-change" && self.changes.editing();
                if cancelled {
                    self.work.question = self.changes.original.take();
                }
                self.changes.hide();
                self.changes.screen = None;
                let empty = self.work.question.as_ref().is_some_and(|q| !q.saved && q.request.text.trim().is_empty());
                if empty {
                    self.work.question = None;
                }
                self.keep(cx);
                self.results.clear();
                self.tab = 1;
                self.status = if cancelled {
                    "Edit cancelled."
                } else if empty {
                    "Request cleared."
                } else {
                    "Request saved."
                }
                .into();
                self.refresh(cx);
            }
            "accept-change" if self.changes.mode == Mode::Reply && self.changes.compared && self.can_ask() => {
                let Some(draft) = self.changes.answer.clone() else { return false };
                let Some(question) = self.work.question.clone().filter(|q| q.saved) else { return false };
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
                    let name = match host.compare(&draft) {
                        Ok(name) => name,
                        Err(error) => return Ok(Answer::CompareFailed(error.to_string())),
                    };
                    let screen = Screen { name, draft, host };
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
            Ok(Answer::CompareFailed(error)) => {
                self.status = format!("Couldn’t open the preview windows. {error}");
            }
            Ok(Answer::Stopped) => self.status = "Preview closed.".into(),
            Ok(Answer::Unsent(error)) => {
                if let Some(question) = self.work.question.as_mut() {
                    question.saved = false;
                }
                self.edit_question(cx);
                self.keep(cx);
                self.status = format!("Request not saved. {error}");
            }
            Ok(answer @ (Answer::Pending | Answer::Picker(_))) => {
                self.changes.mode = Mode::Waiting;
                let question = self.work.question.as_ref().unwrap();
                self.results = question.request.text.clone();
                self.status = match answer {
                    _ if cancelled => "Request saved here.".into(),
                    Answer::Picker(Ok(())) => "Choose an agent in Rex. Your request is saved here.".into(),
                    Answer::Picker(Err(error)) => {
                        self.results.push_str(&format!("\n\n{error}"));
                        "Rex couldn’t open. Your request is saved here.".into()
                    }
                    _ => "No reply yet. Your request is saved here.".into(),
                };
            }
            Ok(Answer::Reply { draft, description, valid }) => {
                self.changes.mode = Mode::Reply;
                self.changes.answer = valid.then_some(draft);
                self.results = description;
                self.status = if valid { "Reply checked. Review Installed and Proposed." } else { "The reply failed its checks. The app is unchanged." }.into();
                self.details.focus(cx);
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

    pub(super) fn compared(&mut self, draft: &str, cx: &mut Cx<Self>) {
        if self.changes.answer.as_deref() == Some(draft) && !self.changes.compared {
            self.changes.compared = true;
            cx.invalidate();
        }
    }

    pub(super) fn change_description(&self) -> String {
        if let Some(screen) = &self.changes.screen { format!("Preview screen “{}”\nThe two windows use sample records.\n\n{}", screen.name, self.results) } else { self.results.clone() }
    }

    fn change_key(&mut self, event: &KeyDownEvent, cx: &mut Cx<Self>) {
        let key = &event.keystroke;
        if key.composing || event.is_held || self.changes.page.read(cx).composing() {
            return;
        }
        let mods = key.modifiers;
        let command = match key.key.as_str() {
            "escape" if self.request.is_some() => "cancel",
            "escape" => "defer-change",
            "enter" if mods.control && !mods.alt && !mods.shift && self.changes.editing() => {
                if self.work.question.as_ref().is_some_and(|q| q.local) {
                    "send-request"
                } else {
                    "choose-agent"
                }
            }
            _ => return,
        };
        if self.operation(command, cx) {
            cx.stop_propagation();
        }
    }

    pub(super) fn change_view(&self, cx: &mut Cx<Self>) -> Element {
        let app = self.info["manifest"]["name"].as_str().unwrap_or(&self.work.app);
        let title = if self.changes.editing() {
            format!("What should change in {app}?")
        } else {
            self.work.question.as_ref().and_then(|q| q.request.rule.as_ref()).map_or_else(|| format!("Request for {app}"), |rule| format!("Request for {rule}"))
        };
        let gap = px(m::WINDOW_INSET / 2.);
        let mut body = div().flex().flex_col().flex_1().min_h_0().p(px(m::SPACING)).gap(gap).child(StringView::new(title).bold(true).cut(true));
        let local = self.work.question.as_ref().is_some_and(|q| q.local);
        if self.changes.editing() {
            let choices = div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(m::WINDOW_INSET))
                .child(RadioButton::new("Ask with Rex", !local).on_select(cx.msg_with(|_| Msg::Command("ask-rex"))))
                .child(RadioButton::new("Save here for later", local).on_select(cx.msg_with(|_| Msg::Command("ask-local"))));
            body = body.child(div().flex_1().min_h_0().child(&self.changes.page)).child(choices).child(StringView::new("Your records and notes stay out of the prompt.").wrap(true));
        } else {
            body = body.child(div().flex_1().min_h_0().child(&self.details));
            if !self.changes.compared
                && let Some(draft) = self.changes.answer.clone()
            {
                let to = cx.messenger();
                cx.after_flush(move |_| {
                    to.send(Msg::Compared(draft));
                });
            }
        }
        if !self.status.is_empty() {
            body = body.child(StringView::new(self.status.clone()).wrap(true));
        }
        let compact = f32::from(cx.viewport_size().width) < 480.;
        let button = |name: &'static str, command: &'static str| {
            Button::new(name).min_width(if compact { 0. } else { m::BUTTON_MIN_WIDTH }).height(m::CONTROL_HEIGHT + 4.).on_click(cx.msg_with(move |_| Msg::Command(command)))
        };
        let mut footer = div().flex().flex_shrink_0().items_center().justify_end().gap(gap);
        if self.request.is_some() {
            footer = footer.child(button("Cancel", "cancel"));
        } else {
            if self.changes.editing() {
                footer = footer.child(button("Cancel", "cancel-change"));
            } else if self.changes.mode == Mode::Waiting {
                footer = footer.child(button("Choose Agent…", "choose-agent"));
            } else if self.changes.answer.is_some() {
                footer = if self.changes.screen.is_some() { footer.child(button("Stop Preview", "stop-preview")) } else { footer.child(button("Compare", "compare-windows")) };
            }
            footer = footer.child(button("Defer", "defer-change"));
            footer = match self.changes.mode {
                Mode::Editing => {
                    let valid = self.work.question.as_ref().is_some_and(|q| !q.request.text.trim().is_empty());
                    let action = if local { button("Ask", "send-request") } else { button("Choose Agent…", "choose-agent") };
                    footer.child(action.enabled(valid))
                }
                Mode::Reply if self.changes.answer.is_some() => footer.child(button("Accept", "accept-change").enabled(self.changes.compared)),
                _ => footer.child(button("Check for Reply", "check-reply")),
            };
        }
        body.child(footer).capture_key_down(cx.listener(|author: &mut Author, event: &KeyDownEvent, cx| author.change_key(event, cx)))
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

    #[test]
    fn the_comparison_includes_changed_checks_and_skips_hidden_controls() {
        use otalk_runtime::{Node, View};
        let sample = |label: &str| {
            let check = Node { kind: "Check".into(), props: [("label".to_owned(), json!(label))].into(), ..Default::default() };
            let mut nodes = vec![check];
            for property in ["secret", "hidden", "away"] {
                let child = Node { kind: "Text".into(), props: [("content".into(), json!("private"))].into(), ..Default::default() };
                nodes.push(Node { kind: "Column".into(), props: [(property.into(), json!(true))].into(), children: vec![child], ..Default::default() });
            }
            json!({"view":View { nodes, ..Default::default() }})
        };
        let result = json!({"before":sample("Marked"),"after":sample("Paid")});
        let review = comparison("Rename the check.", &json!({}), &result);
        assert!(review.starts_with("Rename the check.\n\nInstalled    Marked    unchecked\nProposed    Paid    unchecked"), "{review}");
        assert_eq!(review.matches("Paid").count(), 2);
        assert!(!review.contains("private"));
    }

    #[test]
    fn named_controls_still_compare_the_words_on_screen() {
        use otalk_runtime::{Node, View};
        let sample = |kind: &str, mut props: serde_json::Value| {
            props["name"] = json!("Status");
            let control = Node { kind: kind.into(), props: serde_json::from_value(props).unwrap(), ..Default::default() };
            json!({"view":View { nodes: vec![control], ..Default::default() }})
        };
        for (kind, before, after) in [
            ("Check", json!({"label":"Marked"}), json!({"label":"Paid"})),
            ("Switch", json!({"label":"Marked"}), json!({"label":"Paid"})),
            ("Field", json!({"text":"","hint":"Marked"}), json!({"text":"","hint":"Paid"})),
            ("Editor", json!({"hint":"Marked"}), json!({"hint":"Paid"})),
            ("Choices", json!({"options":["All","Marked"]}), json!({"options":["All","Paid"]})),
            ("Text", json!({"content":"Marked","value":"State"}), json!({"content":"Paid","value":"State"})),
        ] {
            let rendered = json!({"before":sample(kind, before),"after":sample(kind, after)});
            let output = comparison("Rename it.", &json!({}), &rendered);
            assert_eq!(output.matches("Marked").count(), 2, "{kind} {output}");
            assert_eq!(output.matches("Paid").count(), 2, "{kind} {output}");
        }
    }

    #[test]
    fn preview_distinguishes_a_missing_proposal_from_an_empty_screen() {
        let blank = json!({"view":otalk_runtime::View::default()});
        let preview = super::super::preview;
        assert!(!preview(&json!({"before":blank,"after":null})).contains("Proposed view"));
        assert!(preview(&json!({"before":blank,"after":blank})).contains("Proposed view"));
    }

    struct Local {
        registry: Registry,
        changes: mpsc::Sender<String>,
        unavailable: AtomicBool,
    }

    impl TrustedHost for Local {
        fn compare(&self, draft: &str) -> Result<String> {
            ensure!(!self.unavailable.load(Ordering::Acquire), "No preview screen.");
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

        fn choose_agent(&self, request: &ChangeRequest, cancel: &AtomicBool) -> Result<()> {
            let pending = requests::pending(&self.registry, "counter")?;
            let saved = &pending["requests"][0];
            ensure!(saved["id"] == request.id && saved["base"] == request.base && saved["text"] == request.text && saved["rule"] == json!(request.rule));
            ensure!(!cancel.load(Ordering::Acquire));
            self.changes.send(request.id.clone())?;
            ensure!(!self.unavailable.swap(false, Ordering::AcqRel), "Rex is unavailable.");
            Ok(())
        }
    }

    #[test]
    fn choosing_an_agent_retries_the_same_saved_question_after_reopening() -> Result<()> {
        let _lint = Lint::new();
        let root = tempfile::tempdir()?;
        let registry = Registry::new(root.path());
        otalk_tools::activate(&registry, &registry.propose(Package::create("counter", "Counter", "local")?)?, "install")?;
        let (send, observe) = mpsc::channel();
        let host = Arc::new(Local { registry: registry.clone(), changes: send, unavailable: true.into() });
        let open = || {
            let actions = Actions { host: host.clone(), hub: Proxy::new(|_| {}) };
            super::super::open(root.path(), "counter", "Counter", "otalk-ask", None, Some(actions))
        };
        let command = |w: &olo_kit::WindowHandle<Author>, key: &'static str| lint::drawn(w, move |cx| cx.update_main_view(|a: &mut Author, cx| a.command(key, cx)).unwrap());
        let wait = |w: &olo_kit::WindowHandle<Author>| lint::until_drawn(w, "the saved question", |a, _| a.request.is_none() && a.changes.mode == Mode::Waiting);
        let editor = open();
        lint::until_drawn(&editor, "the empty request", |a, _| a.changes.editing());
        lint::drawn(&editor, |cx| cx.headless_text_input(TextInputEvent::Insert("Explain each press.".into())));
        lint::until_drawn(&editor, "the requested text", |a, _| a.work.question.as_ref().is_some_and(|q| q.request.text == "Explain each press."));
        assert_eq!(requests::pending(&registry, "counter")?["requests"], json!([]));
        assert!(observe.try_recv().is_err());
        lint::drawn(&editor, |cx| cx.headless_key_event(KeyDownEvent { keystroke: olo_kit::Keystroke::parse("ctrl-enter").unwrap(), is_held: false }));
        wait(&editor);
        let id = observe.try_recv()?;
        lint::drawn(&editor, |cx| {
            cx.update_main_view(|a: &mut Author, _| {
                assert!(a.work.question.as_ref().unwrap().saved);
                assert!(a.results.contains("Rex is unavailable."), "{}", a.results);
                assert!(a.status.contains("saved"), "{}", a.status);
            })
            .unwrap()
        });
        assert!(command(&editor, "defer-change"));
        olo_kit::store::flush();
        editor.close();
        let reopened = open();
        wait(&reopened);
        assert!(command(&reopened, "check-reply"));
        wait(&reopened);
        assert!(observe.try_recv().is_err());
        assert!(command(&reopened, "choose-agent"));
        wait(&reopened);
        assert_eq!(observe.try_recv()?, id);
        let pending = requests::pending(&registry, "counter")?;
        assert_eq!(pending["requests"].as_array().unwrap().len(), 1);
        assert_eq!(pending["requests"][0]["id"], id);
        assert!(command(&reopened, "revise-request"));
        lint::until_drawn(&reopened, "a separate editable copy", move |a, _| {
            a.changes.editing() && a.work.question.as_ref().is_some_and(|q| !q.saved && q.request.id != id && q.request.text == "Explain each press.")
        });
        assert!(command(&reopened, "cancel-change"));
        assert_eq!(requests::pending(&registry, "counter")?, pending);
        reopened.close();
        Ok(())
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
        let host = Arc::new(Local { registry, changes: send, unavailable: false.into() });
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
        let (send, observe) = mpsc::channel();
        let host = Arc::new(Local { registry: registry.clone(), changes: send, unavailable: false.into() });
        let actions = Actions { host, hub: Proxy::new(|_| {}) };
        let editor = super::super::open(root.path(), "counter", "Counter", "otalk-rules", None, Some(actions));
        let wait = || lint::until_drawn(&editor, "the request editor", |a, _| a.request.is_none());
        let command = |key: &'static str| lint::drawn(&editor, move |cx| cx.update_main_view(|a: &mut Author, cx| a.command(key, cx)).unwrap());
        wait();
        assert!(command("ask-change"));
        lint::drawn(&editor, |cx| cx.headless_text_input(TextInputEvent::Insert("First wording".into())));
        lint::until_drawn(&editor, "the first wording", |a, _| a.work.question.as_ref().is_some_and(|q| q.request.text == "First wording"));
        assert!(command("choose-agent"));
        wait();
        lint::drawn(&editor, |cx| {
            cx.update_main_view(|a: &mut Author, _| {
                assert!(a.changes.editing() && !a.work.question.as_ref().unwrap().saved);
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
        assert!(command("ask-local"));
        assert!(!command("choose-agent"));
        assert!(command("send-request"));
        wait();
        let pending = requests::pending(&registry, "counter")?;
        assert_eq!(pending["requests"].as_array().unwrap().len(), 1);
        assert_eq!(pending["requests"][0]["text"], "Show the next count.");
        assert!(observe.try_recv().is_err());
        editor.close();
        Ok(())
    }

    #[test]
    fn a_permission_review_always_goes_through_the_host() -> Result<()> {
        use crate::permissions;
        let _lint = Lint::new();
        let root = tempfile::tempdir()?;
        let (send, observe) = mpsc::channel();
        let host = Arc::new(Local { registry: Registry::new(root.path()), changes: send, unavailable: false.into() });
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
        let host = Arc::new(Local { registry: registry.clone(), changes: send, unavailable: false.into() });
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
        assert!(display.lines().take(5).any(|s| s.starts_with("Proposed")));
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
        let direct = super::super::open(root.path(), "counter", "Counter", "otalk-ask", None, actions());
        wait(&direct);
        assert_eq!(details(&direct), display);
        host.unavailable.store(true, Ordering::Release);
        assert!(command(&direct, "compare-windows"));
        wait(&direct);
        assert_eq!(details(&direct), display);
        assert!(observe.try_recv().is_err());
        direct.close();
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
