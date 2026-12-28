//! Pairing belongs to the local server. A link lives only in this dialog.
//! A replacement connection or invitation invalidates every old button.

use super::*;
use olo_kit::Cx;
use olo_rex_client::{ControlClient, DevicePolicy, PairedDevice, PairingResponse, PairingStatus, ServerStatus};
use std::sync::Mutex;
use zeroize::Zeroizing;

static DIALOG: Mutex<Option<WindowHandle<Devices>>> = Mutex::new(None);

pub(super) fn refresh() {
    if let Some(dialog) = DIALOG.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        dialog.messenger().send(Event::Refresh);
    }
}

pub(super) fn open() -> ProviderRun {
    let mut current = DIALOG.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(window) = current.as_ref().filter(|window| window.is_open()) {
        window.with(|cx| cx.activate_window());
        return ProviderRun::done(json!({"visible":true}));
    }
    let (tx, opened) = tokio::sync::oneshot::channel();
    let spec = WindowOptions::new("Pair a Device", 460., 280.).floating().fits_content();
    *current = Some(olo_kit::open_window(spec, move |cx| {
        cx.on_next_frame(move |_| {
            let _ = tx.send(());
        });
        let mut dialog = Devices::new();
        dialog.watch_expiry(cx);
        dialog
    }));
    ProviderRun::pending(async move {
        tokio::time::timeout(Duration::from_secs(5), opened)
            .await
            .map_err(|_| "The device list took too long to open.".to_owned())?
            .map_err(|_| "The device list closed before it opened.".to_owned())?;
        Ok(json!({"visible":true}))
    })
}

fn denied(policy: Option<&DevicePolicy>) -> Option<String> {
    let policy = policy?;
    for rule in [policy.remote_access.as_ref(), policy.pairing.as_ref()].into_iter().flatten() {
        if !rule.allowed {
            return Some(rule.reason.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "Your administrator has turned off pairing.".into()));
        }
    }
    None
}

fn local() -> Option<(ControlClient, ServerStatus)> {
    let hub = app_hub()?;
    let state = hub.state.lock().unwrap_or_else(|e| e.into_inner());
    let host = state.hosts.get("local").filter(|h| h.is_local && h.server_socket.is_some())?;
    let client = host.control.as_ref().filter(|c| !c.is_closed())?;
    Some((client.clone(), host.server_status.clone()?))
}

#[derive(Clone)]
enum Operation {
    Invite,
    Cancel(String),
    Confirm(String, String),
    Reject(String, String),
    Remove(PairedDevice),
}

// Reconnecting a device keeps its pairing. Pairing it again can reuse
// the same ID, so confirm the row the user saw, including its date.
fn same_pair(a: &PairedDevice, b: &PairedDevice) -> bool {
    !a.id.is_empty() && a.id == b.id && a.name == b.name && a.paired_at == b.paired_at
}

fn still_paired(chosen: &PairedDevice, current: &PairingStatus) -> bool {
    let mut rows = current.devices.iter().filter(|d| d.id == chosen.id);
    rows.next().is_some_and(|row| same_pair(chosen, row)) && rows.next().is_none()
}

impl Operation {
    fn method(&self) -> &'static str {
        match self {
            Self::Invite => "server.pairing.open",
            Self::Cancel(_) => "server.pairing.close",
            Self::Confirm(..) => "server.pairing.confirm",
            Self::Reject(..) => "server.pairing.reject",
            Self::Remove(_) => "server.pairing.remove",
        }
    }

    fn matches(&self, current: &PairingStatus) -> bool {
        match self {
            Self::Invite => current.open_until.is_none() && current.request.is_none(),
            Self::Cancel(expires) => current.open_until.as_ref() == Some(expires),
            Self::Confirm(id, code) | Self::Reject(id, code) => current.request.as_ref().is_some_and(|r| !r.code.is_empty() && r.code == *code && r.device_id == *id),
            Self::Remove(chosen) => still_paired(chosen, current),
        }
    }

    async fn apply(self, client: &ControlClient) -> Result<PairingResponse, &'static str> {
        let status = client.server_status().await.map_err(|_| "Couldn’t check the local server.")?.payload;
        if !client.supports(self.method()) || !local().is_some_and(|(active, _)| active.same_connection(client)) {
            return Err("The local server changed. Try again.");
        }
        if !self.matches(&status.pairing.unwrap_or_default()) {
            return Err("The device list changed. Check the request again.");
        }
        if matches!(self, Self::Invite | Self::Confirm(..)) && denied(status.device_policy.as_ref()).is_some() {
            return Err("Pairing is turned off on this computer.");
        }
        let response = match self {
            Self::Invite => client.pairing_open(None).await,
            Self::Cancel(_) => client.pairing_close().await,
            Self::Confirm(id, _) => client.pairing_confirm(&id).await,
            Self::Reject(id, _) => client.pairing_reject(&id).await,
            Self::Remove(chosen) => client.pairing_remove(&chosen.id).await,
        };
        response.map(|r| r.payload).map_err(|_| "The server couldn’t change the pairing. Check the device list and try again.")
    }
}

// Dropping an unanswered invitation also covers a dialog closed during
// the open RPC. Check the expiration again before closing the invitation.
struct Invitation {
    expires: String,
    code: Option<Arc<qrcode::QrCode>>,
    client: ControlClient,
}

impl Drop for Invitation {
    fn drop(&mut self) {
        if let Some(hub) = app_hub() {
            let cancel = Operation::Cancel(self.expires.clone());
            let client = self.client.clone();
            hub.rt.spawn(async move {
                let _ = cancel.apply(&client).await;
            });
        }
    }
}

const EXPIRED: &str = "The invitation expired. Create another one to try again.";

enum Event {
    Refresh,
    Expire(String),
    Done(ControlClient, Result<(PairingStatus, Option<Invitation>), &'static str>),
}

struct Devices {
    client: Option<ControlClient>,
    state: PairingStatus,
    blocked: Option<String>,
    invitation: Option<Invitation>,
    confirm_remove: Option<PairedDevice>,
    expiry: Option<(String, olo_kit::TimerId)>,
    expired: Option<String>,
    busy: bool,
    problem: Option<&'static str>,
}

impl Devices {
    fn new() -> Self {
        let mut dialog = Self { client: None, state: PairingStatus::default(), blocked: None, invitation: None, confirm_remove: None, expiry: None, expired: None, busy: false, problem: None };
        dialog.sync();
        dialog
    }

    fn sync(&mut self) {
        let Some((active, status)) = local() else {
            self.client = None;
            self.invitation = None;
            self.confirm_remove = None;
            self.expired = None;
            self.problem = None;
            self.state = PairingStatus::default();
            self.blocked = Some("Connect to the local Rex server to pair a device.".into());
            return;
        };
        if !self.client.as_ref().is_some_and(|old| old.same_connection(&active)) {
            self.invitation = None;
            self.confirm_remove = None;
            self.expired = None;
            self.problem = None;
        }
        self.blocked = denied(status.device_policy.as_ref()).or_else(|| (!active.supports("server.pairing.open")).then(|| "This server does not offer pairing.".into()));
        self.state = status.pairing.unwrap_or_default();
        self.client = Some(active);
        if self.confirm_remove.as_ref().is_some_and(|d| !still_paired(d, &self.state)) {
            self.confirm_remove = None;
        }
        if self.invitation.as_ref().is_some_and(|invite| Some(&invite.expires) != self.state.open_until.as_ref()) {
            self.invitation = None;
        }
    }

    fn expire(&mut self, deadline: String) {
        self.expired = Some(deadline);
        self.state.open_until = None;
        self.invitation = None;
        if self.state.request.is_none() && self.blocked.is_none() {
            self.problem = Some(EXPIRED);
        }
    }

    // The server can report the same open invitation again before its
    // closing event arrives. Never bring an expired code back on screen.
    fn watch_expiry(&mut self, cx: &mut Cx<Self>) {
        if self.expiry.as_ref().is_some_and(|(at, _)| Some(at) == self.state.open_until.as_ref()) {
            return;
        }
        if let Some((_, timer)) = self.expiry.take() {
            cx.cancel(timer);
        }
        if self.problem == Some(EXPIRED) && (self.blocked.is_some() || self.state.request.is_some()) {
            self.problem = None;
        }
        let Some(deadline) = self.state.open_until.clone() else { return };
        let duration = deadline
            .parse::<jiff::Timestamp>()
            .ok()
            .map(|end| Duration::from_millis((end.as_millisecond() - jiff::Timestamp::now().as_millisecond()).max(0) as u64))
            .unwrap_or(Duration::ZERO)
            .min(Duration::from_secs(300));
        if duration.is_zero() || self.expired.as_ref() == Some(&deadline) {
            self.expire(deadline);
            return;
        }
        if self.problem == Some(EXPIRED) {
            self.problem = None;
        }
        let at = deadline.clone();
        let timer = cx.after_do(duration, move |v, cx| v.message(Event::Expire(at), cx));
        self.expiry = Some((deadline, timer));
    }

    fn begin(&mut self, operation: Operation, cx: &mut Cx<Self>) {
        if self.busy || !operation.matches(&self.state) {
            return;
        }
        let Some(client) = self.client.clone() else { return };
        let to = cx.messenger();
        self.problem = None;
        self.busy = true;
        self.confirm_remove = None;
        cx.invalidate();
        the_hub().rt.spawn(async move {
            let result = operation.apply(&client).await.map(|mut response| {
                let invitation = response.link.take().map(Zeroizing::new).zip(response.pairing.open_until.clone()).map(|(link, expires)| {
                    let code = qrcode::QrCode::new(link.as_bytes()).ok().map(Arc::new);
                    Invitation { expires, code, client: client.clone() }
                });
                (response.pairing, invitation)
            });
            to.send(Event::Done(client, result));
        });
    }

    fn action(&self, label: &'static str, operation: Operation, cx: &Cx<Self>) -> Button {
        let allowed = self.client.as_ref().is_some_and(|client| client.supports(operation.method())) && (self.blocked.is_none() || !matches!(operation, Operation::Confirm(..) | Operation::Invite));
        Button::new(label).enabled(!self.busy && allowed).on_click(cx.listener(move |v: &mut Self, _, cx| v.begin(operation.clone(), cx)))
    }
}

fn paired_date(device: &PairedDevice) -> Option<String> {
    let at = device.paired_at.as_deref()?.parse::<jiff::Timestamp>().ok()?;
    let day = olo_kit::when::local_day(at.as_second()).written(true, true);
    Some(format!("{} · {day}", olo_kit::words::tr("Paired")))
}

impl View for Devices {
    type Message = Event;

    fn message(&mut self, message: Event, cx: &mut Cx<Self>) {
        match message {
            Event::Refresh if self.busy => return,
            Event::Refresh => self.sync(),
            Event::Expire(deadline) => {
                if self.state.open_until.as_ref() != Some(&deadline) {
                    return;
                }
                self.expiry = None;
                self.expire(deadline);
            }
            Event::Done(issued, result) => {
                self.busy = false;
                self.sync();
                if !self.client.as_ref().is_some_and(|c| c.same_connection(&issued)) {
                    self.problem = Some("The local server changed. Try again.");
                } else {
                    match result {
                        Err(message) => self.problem = Some(message),
                        Ok((state, invitation)) => {
                            self.state = state;
                            self.invitation = invitation;
                        }
                    }
                }
            }
        }
        self.watch_expiry(cx);
        cx.invalidate();
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        let mut page = div().flex().flex_col().p(px(m::WINDOW_INSET)).gap(px(m::SPACING)).child(StringView::new("This computer").bold(true));
        if let Some(problem) = self.problem {
            page = page.child(StringView::new(problem).lines(3).color(style::c(theme::palette().failure)));
        }
        if let Some(reason) = &self.blocked {
            page = page.child(StringView::new(reason.clone()).lines(4).dim(true));
        }
        if let Some(request) = self.state.request.as_ref() {
            let name = request.name.as_deref().unwrap_or("Device");
            let code = request.code.clone();
            let id = request.device_id.clone();
            page = page
                .child(StringView::new(name.to_owned()).cut(true).bold(true))
                .child(StringView::new("Check that both devices show the same code.").lines(2))
                .child(StringView::new(code.clone()).size(22.).bold(true))
                .child(div().flex().gap(px(m::SPACING)).justify_end().child(self.action("Reject", Operation::Reject(id.clone(), code.clone()), cx)).child(self.action(
                    "Codes Match",
                    Operation::Confirm(id, code),
                    cx,
                )));
        } else if let Some(end) = self.state.open_until.as_ref() {
            if let Some(qr) = self.invitation.as_ref().and_then(|i| i.code.clone()) {
                page = page.child(StringView::new("Scan this code with Rex on the other device.").lines(2)).child(div().flex().justify_center().child(code_drawn(end, qr, 212.)));
            } else {
                page = page.child(StringView::new("A pairing invitation is open on this computer.").lines(2));
            }
            page = page.child(div().flex().justify_end().child(self.action("Cancel Invitation", Operation::Cancel(end.clone()), cx)));
        } else if self.blocked.is_none() {
            page = page.child(StringView::new("Create an invitation to connect Rex on another device.").lines(2)).child(div().flex().justify_end().child(self.action(
                "Create Invitation",
                Operation::Invite,
                cx,
            )));
        }
        if !self.state.devices.is_empty() {
            page = page.child(StringView::new("Paired devices").bold(true));
        }
        for device in &self.state.devices {
            let label = device.name.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| device.id.clone());
            let mut identity = div().flex_1().min_w_0().flex().flex_col().child(StringView::new(label).cut(true));
            if let Some(date) = paired_date(device) {
                identity = identity.child(StringView::new(date).dim(true).wrap(true));
            }
            let mut row = div().flex().items_center().gap(px(m::SPACING)).child(identity).child(StringView::new(if device.connected { "Connected" } else { "Disconnected" }).dim(true));
            if self.confirm_remove.as_ref().is_some_and(|chosen| same_pair(chosen, device)) {
                row = row
                    .child(Button::new("Cancel").on_click(cx.listener(|v, _, cx| {
                        v.confirm_remove = None;
                        cx.invalidate()
                    })))
                    .child(self.action("Remove", Operation::Remove(device.clone()), cx));
            } else {
                let chosen = device.clone();
                row = row.child(Button::new("Remove…").id(format!("rex-pairing-remove-{}", chosen.id)).enabled(!self.busy && !chosen.id.is_empty()).on_click(cx.listener(move |v, _, cx| {
                    if still_paired(&chosen, &v.state) {
                        v.confirm_remove = Some(chosen.clone());
                    }
                    cx.invalidate()
                })));
            }
            page = page.child(row);
        }
        if self.busy {
            page = page.child(StringView::new("Waiting for the local server…").dim(true));
        }
        page.child(div().flex().justify_end().child(Button::new("Done").on_click(|_, cx| cx.close_window())))
    }

    fn window_closing(&mut self, cx: &mut Cx<Self>) {
        if let Some((_, timer)) = self.expiry.take() {
            cx.cancel(timer);
        }
        self.invitation = None;
        DIALOG.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

fn code_drawn(said: &str, code: Arc<qrcode::QrCode>, side: f32) -> Element {
    canvas(move |g, b| {
        let p = theme::palette();
        style::fill_rect(g, b, style::c([255, 255, 255, 255]));
        style::sunken(g, b, &p, false);
        let w = code.width();
        let avail = f32::from(b.size.width).min(f32::from(b.size.height)) - 4.0;
        let scale = g.scale_factor();
        let cell = ((avail / (w + 8) as f32) * scale).floor().max(1.0) / scale;
        let total = cell * w as f32;
        let ox = f32::from(b.left()) + ((f32::from(b.size.width) - total) / 2.0 * scale).round() / scale;
        let oy = f32::from(b.top()) + ((f32::from(b.size.height) - total) / 2.0 * scale).round() / scale;
        let dark = style::c([0, 0, 0, 255]);
        for y in 0..w {
            for x in 0..w {
                if code[(x, y)] == qrcode::Color::Dark {
                    g.paint_quad(olo_kit::fill(Bounds::new(point(px(ox + x as f32 * cell), px(oy + y as f32 * cell)), olo_kit::size(px(cell), px(cell))), dark));
                }
            }
        }
    })
    .paint_key(style::key(said))
    .w(px(side))
    .h(px(side))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_rechecks_the_code_and_invitation_identity() {
        let mut status = PairingStatus::default();
        assert!(Operation::Invite.matches(&status));
        status.open_until = Some("second".into());
        assert!(!Operation::Cancel("first".into()).matches(&status));
        assert!(Operation::Cancel("second".into()).matches(&status));
        assert!(!Operation::Invite.matches(&status));
        status.request = Some(olo_rex_client::PairingRequest { device_id: "tablet".into(), code: "123456".into(), ..Default::default() });
        assert!(!Operation::Confirm("tablet".into(), "654321".into()).matches(&status));
        assert!(!Operation::Reject("phone".into(), "123456".into()).matches(&status));
        assert!(Operation::Confirm("tablet".into(), "123456".into()).matches(&status));
        status.request = None;
        assert!(!Operation::Confirm("tablet".into(), "123456".into()).matches(&status));
    }

    #[test]
    fn an_expired_invitation_cannot_still_offer_cancel() {
        use olo_kit::lint;
        let name = "ui::desktop_actions::pairing::tests::an_expired_invitation_cannot_still_offer_cancel";
        if !crate::ui::client_tests::isolated(name, false) {
            return;
        }
        let _lint = lint::Lint::new();
        let hub = crate::hub::RexHub::test_offline(|_| {});
        let (client, mut requests) = hub.rt.block_on(hub.test_requests_at(Some(75)));
        let window = olo_kit::open_window(WindowOptions::new("Pair a Device", 460., 280.), move |_| {
            let mut view = Devices::new();
            let expires = "2026-06-04T15:00:00Z".to_owned();
            view.client = Some(client.clone());
            view.blocked = None;
            view.state.open_until = Some(expires.clone());
            view.invitation = Some(Invitation { expires, code: None, client });
            view
        });
        lint::drawn(&window, |cx| {
            cx.update_main_view(|view: &mut Devices, cx| {
                view.message(Event::Expire("2026-06-04T14:55:00Z".into()), cx);
                assert!(view.invitation.is_some());
                view.message(Event::Expire("2026-06-04T15:00:00Z".into()), cx);
            })
            .unwrap()
        });
        lint::drawn(&window, |_| ());
        let buttons = lint::nodes(&window).into_iter().filter(|node| node.role == "Button").filter_map(|node| node.name).collect::<Vec<_>>();
        assert!(!buttons.iter().any(|name| name == olo_kit::words::tr("Cancel Invitation")), "{buttons:?}");
        assert!(buttons.iter().any(|name| name == olo_kit::words::tr("Create Invitation")));
        assert!(requests.try_recv().is_err());
        window.close();
    }

    #[test]
    fn a_new_pairing_with_the_same_device_id_needs_a_new_removal_choice() {
        use olo_kit::lint;
        let name = "ui::desktop_actions::pairing::tests::a_new_pairing_with_the_same_device_id_needs_a_new_removal_choice";
        if !crate::ui::client_tests::isolated(name, false) {
            return;
        }
        let _lint = lint::Lint::new();
        let window = olo_kit::open_window(WindowOptions::new("Pair a Device", 460., 350.), |_| {
            let mut view = Devices::new();
            view.blocked = None;
            view.state.devices.push(olo_rex_client::PairedDevice { id: "tablet".into(), name: Some("Desk".into()), paired_at: Some("2026-06-03T15:00:00Z".into()), connected: false });
            view
        });
        let remove = || lint::nodes(&window).into_iter().find(|n| n.role == "Button" && n.name.as_deref() == Some(olo_kit::words::tr("Remove…")));
        lint::drawn(&window, |_| ());
        let date = paired_date(&PairedDevice { paired_at: Some("2026-06-03T15:00:00Z".into()), ..Default::default() }).unwrap();
        assert!(lint::nodes(&window).iter().any(|n| n.name.as_deref() == Some(date.as_str())));
        let row = remove().unwrap();
        let at = olo_kit::point(px(row.x + row.width / 2.), px(row.y + row.height / 2.));
        // The first click only asks for confirmation. Never click Remove.
        lint::drawn(&window, move |cx| cx.headless_click(at));
        lint::until_drawn(&window, "inline device question", |v: &mut Devices, _| v.confirm_remove.is_some());
        for connected in [true, false] {
            lint::drawn(&window, move |cx| {
                cx.update_main_view(|v: &mut Devices, cx| {
                    v.state.devices[0].connected = connected;
                    if !connected {
                        v.state.devices[0].paired_at = Some("2026-06-04T15:00:00Z".into());
                    }
                    cx.invalidate();
                })
                .unwrap()
            });
            lint::drawn(&window, |_| ());
            assert_eq!(remove().is_some(), !connected);
        }
        window.close();
    }

    #[test]
    fn removal_rechecks_the_original_record_against_fresh_server_data() {
        let known = PairedDevice { id: "tablet".into(), name: Some("Desk".into()), ..Default::default() };
        let remove = Operation::Remove(known.clone());
        let mut state = PairingStatus { devices: vec![known.clone()], ..Default::default() };
        assert!(remove.matches(&state));
        state.devices[0].connected = true;
        assert!(remove.matches(&state));
        state.devices[0].paired_at = Some("2026-06-04T15:00:00Z".into());
        assert!(!remove.matches(&state));
        state.devices[0] = PairedDevice { name: Some("Spare".into()), ..known.clone() };
        assert!(!remove.matches(&state));
        state.devices.push(known);
        assert!(!remove.matches(&state));
    }

    #[test]
    fn pairing_dates_use_the_local_day_and_require_a_valid_timestamp() {
        let mut tablet = PairedDevice::default();
        assert!(paired_date(&tablet).is_none());
        tablet.paired_at = Some("unknown".into());
        assert!(paired_date(&tablet).is_none());
        tablet.paired_at = Some("2026-06-05T00:15:00+02:00".into());
        let at = "2026-06-04T22:15:00Z".parse::<jiff::Timestamp>().unwrap();
        let day = olo_kit::when::local_day(at.as_second()).written(true, true);
        assert!(paired_date(&tablet).unwrap().ends_with(&day));
    }

    #[test]
    fn pairing_commands_check_the_current_local_request_before_sending_a_choice() {
        use crate::hub::{HostRuntime, RexHub};
        let name = "ui::desktop_actions::pairing::tests::pairing_commands_check_the_current_local_request_before_sending_a_choice";
        if !crate::ui::client_tests::isolated(name, false) {
            return;
        }
        let hub = RexHub::test_offline(|_| {});
        assert!(crate::ui::HUB.set(hub.clone()).is_ok());
        hub.rt.block_on(async {
            // Only the in-memory fixture can receive these requests.
            let (client, mut peer) = hub.test_requests_at(Some(75)).await;
            let (replacement, mut unused) = hub.test_requests_at(Some(75)).await;
            let mut host = HostRuntime::test_connected("local", Default::default());
            host.is_local = true;
            host.server_socket = Some(Default::default());
            host.server_status = Some(ServerStatus::default());
            host.control = Some(client.clone());
            hub.state.lock().unwrap().hosts.insert("local".into(), host);

            let tablet = PairedDevice { id: "tablet".into(), name: Some("Desk".into()), paired_at: Some("2026-06-03T15:00:00Z".into()), connected: true };
            let current = PairingStatus { devices: vec![tablet.clone()], ..Default::default() };
            let waiting = PairingStatus { request: Some(olo_rex_client::PairingRequest { device_id: "tablet".into(), code: "123456".into(), ..Default::default() }), ..Default::default() };
            let confirm = Operation::Confirm("tablet".into(), "123456".into());
            let wrong = Operation::Confirm("tablet".into(), "654321".into());
            let reject = Operation::Reject("tablet".into(), "123456".into());
            let older = Operation::Remove(PairedDevice { paired_at: Some("2026-05-01T15:00:00Z".into()), ..tablet.clone() });
            let changed = "The device list changed. Check the request again.";
            for (op, state, allow, replace, expected) in [
                (wrong, &waiting, true, false, Err(changed)),
                (confirm.clone(), &waiting, false, false, Err("Pairing is turned off on this computer.")),
                (confirm.clone(), &waiting, true, false, Ok("server.pairing.confirm")),
                (reject, &waiting, true, false, Ok("server.pairing.reject")),
                (older, &current, true, false, Err(changed)),
                (Operation::Remove(tablet), &current, true, false, Ok("server.pairing.remove")),
                (confirm, &waiting, true, true, Err("The local server changed. Try again.")),
            ] {
                let server = async {
                    let (query, reply) = peer.recv().await.unwrap();
                    assert_eq!(query["method"], "server.status");
                    if replace {
                        hub.state.lock().unwrap().hosts.get_mut("local").unwrap().control = Some(replacement.clone());
                    }
                    reply.send(json!({"pid":1,"instance_id":"test","pairing":state,"device_policy":{"pairing":{"allowed":allow}}})).unwrap();
                    if let Ok(method) = expected {
                        let (request, reply) = peer.recv().await.unwrap();
                        assert_eq!(request["method"], method);
                        assert_eq!(request["payload"], json!({"device_id":"tablet"}));
                        reply.send(json!({"pairing":{"state":"answered"}})).unwrap();
                    }
                };
                let (answer, ()) = tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(op.apply(&client), server) }).await.unwrap();
                match expected {
                    Ok(_) => assert_eq!(answer.unwrap().pairing.state, "answered"),
                    Err(problem) => assert_eq!(answer.err(), Some(problem)),
                }
                assert!(peer.try_recv().is_err() && unused.try_recv().is_err());
            }
        });
    }

    #[test]
    fn pairing_preserves_the_administrators_reason() {
        let policy = DevicePolicy { pairing: Some(olo_rex_client::PolicyRule { allowed: false, reason: Some("Restricted by IT.".into()), ..Default::default() }), ..Default::default() };
        assert_eq!(denied(Some(&policy)).as_deref(), Some("Restricted by IT."));
        assert_eq!(denied(None), None);
    }
}
