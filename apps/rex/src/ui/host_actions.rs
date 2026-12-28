//! Host operations start from a local command. A picker captures both the
//! saved record and its current destination. Recheck those before acting.

use super::automation::Permit;
use super::*;
use olo_kit::{Cx, widgets::MenuField};
use olo_rex_client::RexEndpoint;
use tokio::sync::{oneshot, watch};

type Answer = Result<Value, String>;

static CHANGED: std::sync::OnceLock<watch::Sender<()>> = std::sync::OnceLock::new();

pub(super) fn changed() {
    if let Some(notice) = CHANGED.get() {
        let _ = notice.send(());
    }
}

fn changes() -> watch::Receiver<()> {
    CHANGED.get_or_init(|| watch::channel(()).0).subscribe()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Operation {
    Switch,
    Connect,
    Disconnect,
    Remove,
    Restart,
    Forward,
    StopForward,
}

impl Operation {
    fn named(provider: &str) -> Option<Self> {
        Some(match provider {
            "client.host.switch" => Self::Switch,
            "client.host.connect" => Self::Connect,
            "client.host.disconnect" => Self::Disconnect,
            "client.host.remove" => Self::Remove,
            "client.server.restart" => Self::Restart,
            "client.host.forward_port" => Self::Forward,
            "client.host.close_port_forward" => Self::StopForward,
            _ => return None,
        })
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Switch => "Switch",
            Self::Connect => "Connect",
            Self::Disconnect => "Disconnect",
            Self::Remove => "Remove…",
            Self::Restart => "Restart…",
            Self::Forward => "Open Forward…",
            Self::StopForward => "Stop Forward…",
        }
    }

    fn eligible(self, local: bool, state: &HostConnState, saved: bool) -> bool {
        match self {
            Self::Connect => !local && matches!(state, HostConnState::Disconnected | HostConnState::Error(_) | HostConnState::Reconnecting { .. }),
            Self::Disconnect => !local && !matches!(state, HostConnState::Disconnected),
            Self::Remove => !local && saved,
            Self::Switch | Self::Restart | Self::Forward | Self::StopForward => true,
        }
    }
}

#[derive(Clone)]
struct Choice {
    key: String,
    label: String,
    address: String,
    original: Option<String>,
    instance: u64,
}

const GONE: &str = "The host or its connection changed. Choose the host again.";

impl Choice {
    fn current(&self) -> bool {
        let state = the_hub().state.lock().unwrap_or_else(|e| e.into_inner());
        let original = state.settings.saved_hosts.iter().find(|h| h.id == self.key).map(|h| &h.endpoint);
        self.original.as_ref() == original && state.hosts.get(&self.key).is_some_and(|h| h.label == self.label && h.host_instance_id == self.instance && h.endpoint_raw == self.address)
    }
}

fn pick(rows: &[Choice], name: &str) -> Result<Choice, String> {
    if let Some(by_key) = rows.iter().find(|h| h.key == name) {
        return Ok(by_key.clone());
    }
    let mut matching = rows.iter().filter(|h| h.label.eq_ignore_ascii_case(name));
    let answer = matching.next().ok_or("Choose an available host by name or ID.")?;
    if matching.next().is_some() {
        return Err("More than one host has this name. Use its ID.".into());
    }
    Ok(answer.clone())
}

fn unchanged_process(before: &olo_rex_client::ServerStatus, after: &olo_rex_client::ServerStatus) -> bool {
    after.pid != 0
        && after.pid == before.pid
        && !before.instance_id.is_empty()
        && before.instance_id == after.instance_id
        && before.host_id == after.host_id
        && before.session_count == after.session_count
}

struct Picker {
    choices: Vec<Choice>,
    index: usize,
    operation: Operation,
    done: Option<oneshot::Sender<Choice>>,
}

impl View for Picker {
    type Message = ();

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        let labels = self.choices.iter().map(|h| h.label.clone().into()).collect();
        let list = MenuField::new("select-host", labels, self.index).label("Host:").on_change(cx.listener(|v: &mut Self, i: &usize, cx| {
            if *i < v.choices.len() {
                v.index = *i;
                cx.invalidate();
            }
        }));
        let host = &self.choices[self.index];
        div()
            .w_full()
            .p(px(m::WINDOW_INSET))
            .flex()
            .flex_col()
            .gap(px(m::SPACING))
            .child(list)
            .child(StringView::new(host.address.clone()).wrap(true))
            .child(StringView::new(host.key.clone()).dim(true).wrap(true))
            .child(div().flex().justify_end().gap(px(m::SPACING)).mt(px(m::SPACING)).child(Button::new("Cancel").on_click(cx.listener(|_: &mut Self, _, cx| cx.request_close()))).child(
                Button::new(self.operation.verb()).default(true).on_click(cx.listener(|v: &mut Self, _, cx| {
                    if let Some(sender) = v.done.take() {
                        let _ = sender.send(v.choices[v.index].clone());
                    }
                    cx.request_close();
                })),
            ))
    }
}

async fn confirm(permit: &Permit, title: &str, question: &str, verb: &str) -> Result<(), String> {
    let (send, answer) = oneshot::channel();
    let sender = Mutex::new(Some(send));
    let window = widgets::alert::open_protected_alert(title, "warning", question, &[verb, "Cancel"], move |selected| {
        if let Some(sender) = sender.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = sender.send(selected == Some(0));
        }
    });
    permit.prompt(&window)?;
    if answer.await.unwrap_or(false) { permit.waiting() } else { Err("The request was cancelled.".into()) }
}

async fn select(win: WinId, choice: Choice, permit: Permit) -> Answer {
    let window = {
        let registry = wins();
        registry
            .map
            .iter()
            .filter(|(_, w)| w.role == WinRole::Workspace && w.selection.pinned.is_none() && w.selection.terminal && w.selection.host == choice.key)
            .min_by_key(|(id, w)| (!w.selection.active, **id))
            .map(|(_, w)| w.handle.clone())
            .or_else(|| registry.map.get(&win).filter(|w| w.selection.pinned.is_none()).map(|w| w.handle.clone()))
            .ok_or("Choose an unpinned workspace first.")?
    };
    let (tx, rx) = oneshot::channel();
    window.update(move |v, cx| {
        if !choice.current() || v.active_screen.is_some() {
            let _ = tx.send(Err(GONE.into()));
            return;
        }
        if let Err(why) = permit.begin() {
            let _ = tx.send(Err(why));
            return;
        }
        if v.active_host != choice.key {
            v.message(WinMsg::SelectHost(choice.key), cx);
        }
        cx.activate_window();
        let _ = tx.send(Ok(json!({"host":v.active_host, "session":v.active_session})));
    });
    rx.await.map_err(|_| "The workspace closed.".to_owned())?
}

fn forget(hosts: &mut Vec<olo_protocol::RexHost>, id: &str, endpoint: &str, permit: &Permit) -> Result<(), String> {
    let index = hosts.iter().position(|h| h.id == id && h.endpoint.trim() == endpoint && h.moved_to.is_none()).ok_or(GONE)?;
    permit.begin()?;
    hosts.remove(index);
    Ok(())
}

async fn remove(choice: Choice, permit: Permit) -> Answer {
    let question = olo_kit::tr!("Remove “{}” ({}) from saved hosts? This disconnects the host and removes its grants. Its programs keep running.", choice.label, choice.address);
    confirm(&permit, "Remove Host", &question, "Remove Host").await?;
    if !choice.current() {
        return Err(GONE.into());
    }
    let mut notices = changes();
    let original = choice.original.ok_or(GONE)?;
    let key = choice.key;
    let id = key.clone();
    let (tx, rx) = oneshot::channel();
    if !olo_kit::settings::update(move |settings| {
        let _ = tx.send(forget(&mut settings.rex.hosts, &id, &original, &permit));
    }) {
        return Err("Couldn’t reach the desktop settings service.".into());
    }
    rx.await.map_err(|_| GONE)??;
    tokio::time::timeout(Duration::from_secs(10), async move {
        loop {
            if !the_hub().state.lock().unwrap_or_else(|e| e.into_inner()).hosts.contains_key(&key) {
                return Ok(json!({"removed":key}));
            }
            notices.changed().await.map_err(|_| GONE)?;
        }
    })
    .await
    .map_err(|_| "The desktop didn’t confirm the removal.".to_owned())?
}

async fn connected(key: &str, instance: u64, previous: Option<&str>) -> Answer {
    let mut notices = changes();
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            {
                let state = the_hub().state.lock().unwrap_or_else(|e| e.into_inner());
                let host = state.hosts.get(key).filter(|h| h.host_instance_id == instance).ok_or(GONE)?;
                match &host.conn_state {
                    HostConnState::Error(why) if !host.awaiting_connection() => return Err(why.clone()),
                    HostConnState::Disconnected if !host.awaiting_connection() => return Err("The host was disconnected.".to_owned()),
                    HostConnState::Connected if previous.is_none() || host.server_status.as_ref().is_some_and(|s| !s.instance_id.is_empty() && Some(s.instance_id.as_str()) != previous) => {
                        let mut result = json!({"host":key, "endpoint":host.endpoint_raw, "api_revision":host.api_revision()});
                        if let Some(known) = crate::hub::routes::duplicate(&state, key) {
                            result["also_saved_as"] = json!(known.key);
                        }
                        return Ok(result);
                    }
                    _ => {}
                }
            }
            notices.changed().await.map_err(|_| GONE)?;
        }
    })
    .await
    .map_err(|_| "Rex hasn’t confirmed the connection. Check the host’s status.".to_owned())?
}

async fn restart(choice: Choice, permit: Permit) -> Answer {
    use olo_rex_client::{
        provision::{self, RootBy, Runner},
        tune::RexScope,
    };
    let hub = the_hub();
    let (control, endpoint) = {
        let state = hub.state.lock().unwrap_or_else(|e| e.into_inner());
        let host = state.hosts.get(&choice.key).ok_or(GONE)?;
        (host.control.clone().ok_or(GONE)?, host.endpoint.clone().ok_or(GONE)?)
    };
    let status = control.server_status().await.map_err(|e| e.to_string())?.payload;
    let sessions = control.session_list().await.map_err(|e| e.to_string())?.payload;
    let mut over = match endpoint {
        RexEndpoint::Local { autostart: true } if choice.key == "local" => None,
        RexEndpoint::Ssh { target, .. } => {
            let runner = hub.over_ssh(target, None, RootBy::Login);
            if runner.rex_scope().is_none() {
                return Err("Manage this custom socket on the server.".into());
            }
            Some(runner)
        }
        _ => return Err("Ask this server’s administrator to restart it.".into()),
    };
    let shared = over.as_ref().is_some_and(|r| r.rex_scope() == Some(RexScope::Shared));
    let warning = if shared { "Restarting the shared server needs administrator access and ends everyone’s programs." } else { "Restarting the server ends every program in its open sessions." };
    let question = olo_kit::tr!("Restart Rex on {}? Open sessions on this server · {}\n{}", choice.address, status.session_count, olo_kit::words::tr(warning));
    confirm(&permit, "Restart Rex Server", &question, "Restart").await?;
    if !choice.current() {
        return Err(GONE.into());
    }
    let current = control.server_status().await.map_err(|e| e.to_string())?.payload;
    if !unchanged_process(&status, &current) || sessions != control.session_list().await.map_err(|e| e.to_string())?.payload {
        return Err(GONE.into());
    }
    if let Some(runner) = &mut over {
        if shared && provision::can_sudo(runner).await {
            runner.root_by = RootBy::Sudo;
        }
        let service = if shared { "systemctl" } else { "systemctl --user" };
        let command = format!(r#"[ "$({service} show --value --property=MainPID rex.service)" = "{}" ] && {service} try-restart rex.service"#, current.pid);
        permit.begin()?;
        let ran = runner.run(shared, &command, &mut |_| {}).await.map_err(|e| e.why)?;
        if !ran.ok() {
            return Err("The managed service didn’t confirm the restart. Check its Server window.".into());
        }
    } else {
        permit.begin()?;
        control.server_stop().await.map_err(|e| e.to_string())?;
    }
    connected(&choice.key, choice.instance, Some(&current.instance_id)).await
}

impl RexWindow {
    pub(super) fn host_action(&mut self, provider: &str, args: Option<&Value>, _cx: &mut Cx<Self>) -> Option<ProviderRun> {
        crate::alternate::profile()?;
        if matches!(provider, "app.add_host" | "client.host.add") {
            return Some(windows::blocking(|| {
                windows::preferences("rex", Some("add-host".into()))?;
                Ok(json!({"requested":"add-host"}))
            }));
        }
        let operation = Operation::named(provider)?;
        let permit = Permit::current().unwrap_or_default();
        if let Err(why) = permit.waiting() {
            return Some(ProviderRun::refused(why));
        }
        if self.role != WinRole::Workspace || self.active_screen.is_some() {
            return Some(ProviderRun::refused("Choose the Rex workspace first."));
        }
        let hub = the_hub();
        let rows: Vec<_> = {
            let state = hub.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .host_order
                .iter()
                .filter_map(|key| {
                    let host = state.hosts.get(key)?;
                    let original = state.settings.saved_hosts.iter().find(|h| h.id == *key).map(|h| h.endpoint.clone());
                    if !operation.eligible(host.is_local, &host.conn_state, original.is_some()) {
                        return None;
                    }
                    if !host.is_local && crate::hub::routes::validate(&host.endpoint_raw).is_err() {
                        return None;
                    }
                    Some(Choice { key: key.clone(), original, label: host.label.clone(), address: host.endpoint_raw.clone(), instance: host.host_instance_id })
                })
                .collect()
        };
        if rows.is_empty() {
            return Some(ProviderRun::refused("There’s no available host for this action."));
        }
        let win = self.id;
        let selection = args.and_then(|a| a["host"].as_str()).or_else(|| matches!(operation, Operation::Forward | Operation::StopForward | Operation::Restart).then_some(self.active_host.as_str()));
        let (tx, rx) = oneshot::channel();
        if let Some(name) = selection {
            match pick(&rows, name) {
                Ok(choice) => {
                    let _ = tx.send(choice);
                }
                Err(why) => return Some(ProviderRun::refused(why)),
            }
        } else {
            let index = rows.iter().position(|r| r.key == self.active_host).unwrap_or(0);
            let window = olo_kit::open_window(WindowOptions::new("Choose a Host", 400., 180.).dialog(), move |_| Picker { choices: rows, index, operation, done: Some(tx) });
            if let Err(why) = permit.prompt(&window) {
                return Some(ProviderRun::refused(why));
            }
        }
        Some(ProviderRun::pending(async move {
            let choice = rx.await.map_err(|_| "Host selection cancelled.")?;
            permit.waiting()?;
            if !choice.current() {
                return Err(GONE.into());
            }
            match operation {
                Operation::Switch => select(win, choice, permit).await,
                Operation::Disconnect => {
                    permit.begin()?;
                    hub.disconnect_host_and_wait(&choice.key).await;
                    Ok(json!({"disconnected":choice.key}))
                }
                Operation::Connect => {
                    permit.begin()?;
                    hub.connect_host(&choice.key);
                    connected(&choice.key, choice.instance, None).await
                }
                Operation::Remove => remove(choice, permit).await,
                Operation::Restart => restart(choice, permit).await,
                Operation::Forward | Operation::StopForward => routes::request(&choice.key, operation == Operation::StopForward, permit).await,
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: &str, label: &str) -> Choice {
        Choice { key: key.into(), label: label.into(), address: "ssh://user@box".into(), original: Some("ssh://user@box".into()), instance: 1 }
    }

    #[test]
    fn cancellation_after_confirmation_never_removes_a_saved_host() {
        let original = olo_protocol::RexHost { id: "work".into(), endpoint: "ssh://alice@box".into(), ..Default::default() };
        let mut hosts = vec![original.clone()];
        let (permit, request) = Permit::test(Instant::now() + Duration::from_secs(60));
        permit.waiting().unwrap();
        request.cancel();
        assert!(forget(&mut hosts, &original.id, &original.endpoint, &permit).is_err());
        assert_eq!(hosts, [original.clone()]);
        assert!(forget(&mut hosts, &original.id, "ssh://bo@box", &Permit::default()).is_err());
        assert_eq!(hosts, [original.clone()]);
        forget(&mut hosts, &original.id, &original.endpoint, &Permit::default()).unwrap();
        assert!(hosts.is_empty());
    }

    #[test]
    fn a_saved_id_wins_over_a_label_and_duplicate_names_require_an_id() {
        let rows = [row("one", "Dev"), row("two", "dev"), row("three", "one")];
        assert_eq!(pick(&rows, "one").unwrap().key, "one");
        assert!(pick(&rows, "Dev").is_err());
        assert!(pick(&rows, "absent").is_err());
    }

    #[test]
    fn replacing_a_process_or_opening_another_session_invalidates_consent() {
        let before = olo_rex_client::ServerStatus { pid: 92, instance_id: "first".into(), host_id: Some("alice".into()), session_count: 2, ..Default::default() };
        assert!(unchanged_process(&before, &before));
        for after in [
            olo_rex_client::ServerStatus { pid: 93, ..before.clone() },
            olo_rex_client::ServerStatus { instance_id: "next".into(), ..before.clone() },
            olo_rex_client::ServerStatus { host_id: Some("ben".into()), ..before.clone() },
            olo_rex_client::ServerStatus { session_count: 3, ..before.clone() },
        ] {
            assert!(!unchanged_process(&before, &after));
        }
    }

    #[test]
    fn connecting_and_removing_never_select_the_local_server() {
        let offline = HostConnState::Disconnected;
        let online = HostConnState::Connected;
        for op in [Operation::Connect, Operation::Disconnect, Operation::Remove] {
            assert!(!op.eligible(true, &offline, true));
            assert!(!op.eligible(true, &online, true));
        }
        assert!(!Operation::Remove.eligible(false, &online, false));
        assert!(Operation::Connect.eligible(false, &HostConnState::Error("declined".into()), true));
        assert!(Operation::Disconnect.eligible(false, &online, true));
        assert!(!Operation::Disconnect.eligible(false, &offline, true));
    }
}
