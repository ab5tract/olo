//! Only coarse connection facts travel to OTalk. A click returns a fixed
//! tool name. Resolve the current workspace and recheck its permissions
//! here, before entering a native chooser or a command provider.

mod inspection;

use super::{HostConnState, HubState, RexWindow, WinRole, app_hub, keymap, preferences, routes, sign_in};
use olo_kit::Cx;
use olo_rex_client::{RexEndpoint, provision::SHARED_SOCKET};
use std::sync::atomic::{AtomicU64, Ordering};

// The terminal can draw many frames between changes to a host.
// Each workspace tracks the selection it last reported independently.
static REVISION: AtomicU64 = AtomicU64::new(1);

pub(super) fn changed() {
    REVISION.fetch_add(1, Ordering::Relaxed);
}

#[derive(Default)]
pub(super) struct Reported {
    revision: u64,
    host: String,
    session: Option<String>,
    pinned: bool,
    blocked: bool,
    event: String,
}

impl Reported {
    fn current(&self, revision: u64, host: &str, session: Option<&str>, pinned: bool, blocked: bool) -> bool {
        self.revision == revision && self.host == host && self.session.as_deref() == session && self.pinned == pinned && self.blocked == blocked
    }
}

#[derive(Clone, Copy)]
enum Action {
    Command(&'static str),
    Preferences(&'static str, &'static str),
    Restart,
    Edit,
    Routes,
    Temporary(olo_rex_client::tunnel::approved::Lifetime),
    Agent,
    SignIn,
    Inspect(inspection::Topic),
    Server { update: bool },
}

const TOOLS: &[(&str, &str, Action)] = &[
    ("host-switch", "Switch Hosts…", Action::Command("client.host.switch")),
    ("host-add", "Add Host…", Action::Command("client.host.add")),
    ("host-connect", "Connect to Host…", Action::Command("client.host.connect")),
    ("host-disconnect", "Disconnect from Host…", Action::Command("client.host.disconnect")),
    ("host-edit", "Edit Host…", Action::Edit),
    ("host-remove", "Remove Host…", Action::Command("client.host.remove")),
    ("host-new-session", "New Session on Host…", Action::Command("session.new.on_host")),
    ("host-sessions", "Switch Sessions…", Action::Command("session.switch")),
    ("host-routes", "Routes and Forwards…", Action::Routes),
    ("host-forward", "Forward a Port…", Action::Command("client.host.forward_port")),
    ("host-after", "15 Minutes…", Action::Temporary(routes::FIFTEEN_MINUTES)),
    ("host-idle", "10 Minutes Idle…", Action::Temporary(routes::TEN_IDLE)),
    ("host-stop-forward", "Stop Forwarding a Port…", Action::Command("client.host.close_port_forward")),
    ("host-agent", "SSH Agent…", Action::Agent),
    ("host-pair", "Pair a Device…", Action::Command("client.pair_device")),
    ("host-sign-in", "Sign In…", Action::SignIn),
    ("host-details", "Running Server…", Action::Inspect(inspection::Topic::Build)),
    ("host-access", "Device Access…", Action::Inspect(inspection::Topic::Access)),
    ("host-grants", "Host Permissions…", Action::Command("host.permissions")),
    ("host-sound", "Sound Preferences…", Action::Preferences("sound", "Devices")),
    ("host-notifications", "Notifications…", Action::Preferences("notifications", "Applications")),
    ("host-tailnet", "Tailscale Status…", Action::Inspect(inspection::Topic::Tailnet)),
    ("host-server", "Manage Rex Server…", Action::Server { update: false }),
    ("host-update", "Check Server Update…", Action::Server { update: true }),
    ("host-diagnostics", "Diagnostics…", Action::Command("client.diagnostics")),
    ("host-resources", "Server Resources…", Action::Inspect(inspection::Topic::Resources)),
    ("host-restart", "Restart Rex Server…", Action::Restart),
];

pub(super) fn named(name: &str) -> Option<(&'static str, &'static str)> {
    TOOLS.iter().find(|entry| entry.0 == name).map(|&(id, title, _)| (id, title))
}

struct Facts(Vec<&'static str>);

impl Facts {
    fn from_state(state: &HubState, key: &str, pinned: bool) -> Self {
        let mut flags = Vec::new();
        if pinned {
            flags.push("pinned");
        }
        if state.host_order.len() > 1 {
            flags.push("multiple");
        }
        let Some(host) = state.hosts.get(key) else {
            flags.push("missing");
            return Self(flags);
        };
        flags.push(if host.is_local { "local" } else { "remote" });
        let control = host.control.as_ref().filter(|c| !c.is_closed() && matches!(host.conn_state, HostConnState::Connected));
        flags.push(match host.conn_state {
            HostConnState::Connecting => "waiting",
            HostConnState::Reconnecting { .. } => "retry",
            HostConnState::Error(_) => "failed",
            HostConnState::Disconnected => "offline",
            HostConnState::Connected if control.is_some() => "ready",
            HostConnState::Connected => "waiting",
        });
        if !host.is_local && state.settings.saved_hosts.iter().any(|h| h.id == key) {
            flags.push("saved");
        }
        if let Some(control) = control {
            if control.supports("server.status") {
                inspection::report(&mut flags, host, control);
            }
            if !host.session_summaries.is_empty() {
                flags.push("session");
                if control.supports("session.new_block") && control.supports("session.own_block") && control.supports("data.connect") {
                    flags.push("forward");
                }
            }
            if host.is_local && host.server_socket.is_some() {
                if matches!(host.endpoint, Some(RexEndpoint::Local { autostart: true })) {
                    flags.push("package");
                    if control.supports("server.stop") {
                        flags.push("restart");
                    }
                }
                if let Some(status) = &host.server_status
                    && control.supports("server.pairing.open")
                    && status.device_policy.as_ref().is_none_or(|p| p.remote_access.as_ref().is_none_or(|rule| rule.allowed) && p.pairing.as_ref().is_none_or(|rule| rule.allowed))
                {
                    flags.push("pair");
                }
            }
        }
        if !host.is_local {
            if matches!(host.endpoint.as_ref(), Some(ep) if ep.account().is_some()) {
                flags.push("login");
            }
            // A failed SSH connection may need setup or repair. The saved
            // target still determines which service we can inspect.
            if let crate::setup::Address::Ssh(target) = crate::setup::address(&host.endpoint_raw)
                && crate::hub::routes::validate(&host.endpoint_raw).is_ok()
            {
                flags.push("ssh");
                let socket = target.socket_path.as_deref();
                if socket.is_none() || socket == Some(SHARED_SOCKET) {
                    flags.push("manage");
                    if socket == Some(SHARED_SOCKET) {
                        flags.push("shared");
                    }
                    if control.is_some() && matches!(host.endpoint, Some(RexEndpoint::Ssh { .. })) {
                        flags.push("restart");
                    }
                }
            }
        }
        Self(flags)
    }

    fn event(&self) -> String {
        format!("hosts:{}", self.0.join(" "))
    }

    // The VM can draw any sheet, including one from an older frame.
    // A page or a flag sent back by the VM never authorizes an action.
    fn admits(&self, name: &str) -> bool {
        let has = |flag| self.0.contains(&flag);
        if has("blocked") {
            return false;
        }
        match name {
            "host-add" => true,
            "host-switch" => has("multiple") && !has("pinned"),
            "host-connect" => has("remote") && (has("offline") || has("failed") || has("retry")),
            "host-disconnect" => has("remote") && !has("offline"),
            "host-edit" | "host-remove" => has("remote") && has("saved"),
            "host-new-session" => has("ready") && !has("pinned"),
            "host-sessions" => has("ready") && has("session") && !has("pinned"),
            "host-grants" => has("local") || has("remote") && has("saved"),
            "host-sound" | "host-notifications" | "host-routes" | "host-diagnostics" => has("local") || has("remote"),
            "host-forward" | "host-after" | "host-idle" => has("ready") && has("forward"),
            "host-stop-forward" => has("listening"),
            "host-agent" => has("ssh"),
            "host-pair" => has("pair"),
            "host-sign-in" => has("signin"),
            "host-details" | "host-access" => has("ready") && has("server"),
            "host-tailnet" => has("ready") && has("server") && has("tailnet"),
            "host-server" | "host-update" => has("manage"),
            "host-resources" => has("local") && has("ready") && has("resources"),
            "host-restart" => has("ready") && has("restart"),
            _ => false,
        }
    }
}

impl RexWindow {
    pub(super) fn host_tools_blocked(&self) -> bool {
        crate::alternate::profile().is_none() || self.role != WinRole::Workspace || self.active_screen.is_some() || self.overlay.is_some()
    }

    fn host_tool_facts(&self) -> Facts {
        let unavailable = || Facts(vec!["blocked"]);
        if self.host_tools_blocked() {
            return unavailable();
        }
        let Some(hub) = app_hub() else { return unavailable() };
        let mut facts = {
            let state = hub.state.lock().unwrap_or_else(|e| e.into_inner());
            Facts::from_state(&state, &self.active_host, self.presentation.pinned.is_some())
        };
        if !facts.0.contains(&"missing") && !hub.listener_rows(&self.active_host).is_empty() {
            facts.0.push("listening");
        }
        if facts.0.contains(&"remote") && hub.plugin_sign_in(&self.active_host).is_some() {
            facts.0.push("signin");
        }
        facts
    }

    pub(super) fn report_host_tools(&mut self, cx: &mut Cx<Self>) {
        let revision = REVISION.load(Ordering::Relaxed);
        let pinned = self.presentation.pinned.is_some();
        let blocked = self.host_tools_blocked();
        if self.presentation.last_host_tools.current(revision, &self.active_host, self.active_session.as_deref(), pinned, blocked) {
            return;
        }
        let event = self.host_tool_facts().event();
        let previous = &mut self.presentation.last_host_tools;
        let new_host = previous.host != self.active_host;
        previous.revision = revision;
        previous.host.clone_from(&self.active_host);
        previous.session.clone_from(&self.active_session);
        previous.pinned = pinned;
        previous.blocked = blocked;
        if new_host || previous.event != event {
            previous.event.clone_from(&event);
            cx.emit(event);
        }
    }

    pub(super) fn open_host_tool(&mut self, id: &str, cx: &mut Cx<Self>) {
        if !cx.is_window_active() || !sign_in::available() {
            return;
        }
        let Some(&(_, title, action)) = TOOLS.iter().find(|item| item.0 == id) else { return };
        let facts = self.host_tool_facts();
        if !facts.admits(id) {
            cx.emit(facts.event());
            return;
        }
        match action {
            Action::Command(command) => {
                // Unknown names must not resolve to commands registered by a server.
                if keymap::action_spec(command).is_some() {
                    self.run_command(command, None, cx).local(self.id);
                }
            }
            Action::Preferences(panel, tab) => {
                super::windows::blocking(move || {
                    super::windows::preferences(panel, Some(tab.into()))?;
                    Ok(serde_json::Value::Null)
                })
                .local(self.id);
            }
            Action::Restart => self.restart_selected_host().local(self.id),
            Action::Edit => super::host_actions::saved::edit(&self.active_host).local(self.id),
            Action::Routes => routes::open(&self.active_host),
            Action::Temporary(limit) => routes::open_with(&self.active_host, Some(limit)),
            Action::Inspect(topic) => inspection::open(&self.active_host, topic),
            Action::Server { update } => routes::server::open(&self.active_host, update),
            Action::Agent => {
                if let Err(why) = preferences::open(Some("client.setting.remote_hosts.ssh.agent")) {
                    super::Feedback::start(self.id).problem(title, why);
                }
            }
            Action::SignIn => {
                if let Some((host, message)) = app_hub().and_then(|hub| hub.plugin_sign_in(&self.active_host)) {
                    sign_in::network_login(host, &message);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{HostRuntime, RexHub};

    #[test]
    fn a_host_switch_recomputes_the_page_without_waiting_for_a_hub_notice() {
        let shown = Reported { revision: 7, host: "work".into(), session: Some("first".into()), ..Default::default() };
        assert!(shown.current(7, "work", Some("first"), false, false));
        assert!(!shown.current(7, "home", Some("first"), false, false));
        assert!(!shown.current(7, "work", Some("second"), false, false));
        assert!(!shown.current(7, "work", Some("first"), true, false));
        assert!(!shown.current(7, "work", Some("first"), false, true));
        assert!(!shown.current(8, "work", Some("first"), false, false));
    }

    #[test]
    fn host_tools_never_accept_a_host_or_command_from_the_page() {
        for command in ["host.connect:other", "host-add?host=other", "host.server", "client.server.restart", "host-restart ", ""] {
            assert!(named(command).is_none());
            assert!(!Facts(vec!["local", "ready", "restart"]).admits(command));
        }
        assert!(TOOLS.iter().any(|&(id, _, action)| id == "host-restart" && matches!(action, Action::Restart)));
        for &(id, label, action) in TOOLS {
            assert_eq!(named(id), Some((id, label)));
            assert!(!Facts(vec!["blocked"]).admits(id));
            if let Action::Command(command) = action {
                assert!(keymap::action_spec(command).is_some(), "{command}");
            }
        }
    }

    #[test]
    fn permission_tools_have_fixed_targets_and_never_choose_another_host() {
        assert!(Facts(vec!["local", "offline"]).admits("host-grants"));
        assert!(Facts(vec!["remote", "saved", "offline"]).admits("host-grants"));
        assert!(!Facts(vec!["remote", "ready"]).admits("host-grants"));
        assert!(!Facts(vec!["remote", "saved", "retry", "server"]).admits("host-access"));
        for id in ["host-grants", "host-access", "host-notifications", "host-sound"] {
            assert!(Facts(vec!["remote", "saved", "ready", "server"]).admits(id));
            assert!(!Facts(vec!["missing"]).admits(id));
            assert!(!Facts(vec!["blocked", "local"]).admits(id));
            assert!(named(&format!("{id}:other")).is_none());
        }
        for name in ["client.permissions", "host.permissions"] {
            assert_eq!(keymap::action_spec(name).unwrap().permission, keymap::Permission::LocalOnly);
        }
    }

    #[test]
    fn editing_needs_an_unblocked_saved_remote_host() {
        assert!(Facts(vec!["remote", "saved", "offline"]).admits("host-edit"));
        assert!(!Facts(vec!["local", "ready"]).admits("host-edit"));
        assert!(!Facts(vec!["remote", "ready"]).admits("host-edit"));
        assert!(!Facts(vec!["remote", "saved", "blocked"]).admits("host-edit"));
        assert!(named("host-edit:other").is_none());
    }

    #[test]
    fn the_host_summary_omits_identity_and_rechecks_a_lost_connection() {
        let hub = RexHub::test_offline(|_| {});
        let (ctrl, _rpc) = hub.rt.block_on(hub.test_requests_at(Some(75)));
        let mut host = HostRuntime::test_connected("private", Default::default());
        host.endpoint_raw = "ssh://alice@secret.example".into();
        host.label = "Confidential".into();
        host.endpoint = Some(RexEndpoint::parse_login(&host.endpoint_raw, Default::default(), None).unwrap());
        host.control = Some(ctrl);
        let mut state = hub.state.lock().unwrap();
        state.hosts.insert("private".into(), host);
        let facts = Facts::from_state(&state, "private", false);
        assert_eq!(facts.event(), "hosts:remote ready server ssh manage restart");
        assert!(facts.admits("host-details"));
        assert!(facts.admits("host-access"));
        assert!(!facts.admits("host-tailnet"));
        assert!(!facts.admits("host-resources"));
        assert!(facts.admits("host-restart"));
        assert!(!facts.admits("host-stop-forward"));
        let host = state.hosts.get_mut("private").unwrap();
        host.control = None;
        host.conn_state = HostConnState::Disconnected;
        let offline = Facts::from_state(&state, "private", false);
        assert!(offline.admits("host-connect"));
        assert!(!offline.admits("host-restart"));
        assert!(!offline.admits("host-forward"));
        assert!(!offline.admits("host-after"));
        assert!(!offline.admits("host-idle"));
        assert!(!offline.admits("host-pair"));
        assert!(!offline.admits("host-details"));
        assert!(!offline.admits("host-access"));
    }

    #[test]
    fn a_device_policy_change_removes_pairing_from_the_live_host() {
        use olo_rex_client::{DevicePolicy, PolicyRule, ServerStatus};
        let hub = RexHub::test_offline(|_| {});
        let (ctrl, _rpc) = hub.rt.block_on(hub.test_requests_at(Some(75)));
        let mut host = HostRuntime::test_connected("local", Default::default());
        host.is_local = true;
        host.server_socket = Some("/private/rex.sock".into());
        host.endpoint = Some(RexEndpoint::Local { autostart: true });
        host.control = Some(ctrl);
        host.server_status = Some(ServerStatus::default());
        let mut state = hub.state.lock().unwrap();
        state.hosts.insert("local".into(), host);
        let before = Facts::from_state(&state, "local", false);
        assert!(before.admits("host-pair"));
        assert!(before.admits("host-resources"));
        assert!(!before.admits("host-server"));
        assert!(!before.admits("host-disconnect"));
        state.hosts.get_mut("local").unwrap().server_status.as_mut().unwrap().device_policy =
            Some(DevicePolicy { remote_access: Some(PolicyRule { allowed: false, reason: Some("private policy".into()), ..Default::default() }), ..Default::default() });
        let after = Facts::from_state(&state, "local", false);
        assert!(!after.admits("host-pair"));
        assert!(after.admits("host-diagnostics"));
        assert!(after.admits("host-access"));
        assert!(after.0.contains(&"limited"));
        assert!(!after.event().contains("private"));
    }

    #[test]
    fn custom_socket_and_pinned_workspace_keep_their_boundaries() {
        let hub = RexHub::test_offline(|_| {});
        let mut host = HostRuntime::test_connected("custom", Default::default());
        host.endpoint_raw = "ssh://alice@box/run/private.sock".into();
        let mut state = hub.state.lock().unwrap();
        state.hosts.insert("custom".into(), host);
        let facts = Facts::from_state(&state, "custom", true);
        assert!(!facts.admits("host-server"));
        assert!(!facts.admits("host-update"));
        assert!(!facts.admits("host-sessions"));
        assert!(!facts.admits("host-switch"));
        assert!(!facts.admits("host-remove"));
        state.hosts.get_mut("custom").unwrap().endpoint_raw = "ssh://alice:password@box".into();
        let invalid = Facts::from_state(&state, "custom", false);
        assert!(!invalid.admits("host-server"));
        assert!(!invalid.admits("host-update"));
        assert!(!invalid.event().contains("password"));
    }
}
