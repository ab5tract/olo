//! A security key's touches, as the events of its own keyboard come
//! (`security_key`): which of them type, what starts the count of them
//! again, and what becomes of one the screen locks on. Each event has a
//! time made up here, so nothing waits: what was typed is read as soon as
//! its keys are in.
use std::sync::Arc;

use olo_protocol::SyntheticEvent;
use smithay::{backend::input::DeviceCapability, input::keyboard::xkb};
use wayland_protocols::ext::session_lock::v1::client::{ext_session_lock_surface_v1::ExtSessionLockSurfaceV1, ext_session_lock_v1::ExtSessionLockV1};

use super::*;
use crate::{
    input_handler::places_ask_tests::pen,
    input_thread::{Button, Key, test_device},
};

const SECOND: u64 = 1_000_000;
const ENTER: u32 = 28;
/// What the key holds: S, then Right.
const CODE: [u32; 2] = [31, 106];
/// The same, as each key goes down and comes up.
const TYPED: [(u32, bool); 4] = [(31, true), (31, false), (106, true), (106, false)];
/// A key of the ordinary keyboard's: A.
const OTHER: u32 = 30;

/// The person's keyboards at the moment `now`, in microseconds.
struct Hands {
    yubikey: Dev,
    keyboard: Dev,
    now: u64,
}

impl Hands {
    fn new(rig: &mut Rig) -> Self {
        let mut yubikey = test_device(1, "Yubico YubiKey OTP+FIDO+CCID", DeviceCapability::Keyboard);
        let ids = Arc::get_mut(&mut yubikey.0).unwrap();
        (ids.vendor, ids.product) = (0x1050, 0x0407);
        let keyboard = test_device(2, "keyboard", DeviceCapability::Keyboard);
        for device in [&yubikey, &keyboard] {
            rig.state.on_device_added::<Threaded>(device.clone());
        }
        Self { yubikey, keyboard, now: 100 * SECOND }
    }

    /// A key, 4 ms after the last.
    fn key(&mut self, rig: &mut Rig, on_yubikey: bool, key: u32, pressed: bool) {
        self.now += 4_000;
        let device = if on_yubikey { &self.yubikey } else { &self.keyboard };
        let data = Key { code: (key + 8).into(), pressed, count: u32::from(pressed) };
        rig.state.keyboard_key_to_action::<Threaded>(Ev { time: self.now, device: device.clone(), data });
    }

    fn strokes(&mut self, rig: &mut Rig, on_yubikey: bool, keys: &[u32]) {
        for key in keys {
            for pressed in [true, false] {
                self.key(rig, on_yubikey, *key, pressed);
            }
        }
    }

    /// The security key touched, a second after the last thing done.
    fn touch(&mut self, rig: &mut Rig, enter: bool) {
        self.now += SECOND;
        self.strokes(rig, true, &CODE);
        if enter {
            self.strokes(rig, true, &[ENTER]);
        }
    }
}

/// A window that has the keyboard.
fn window(rig: &mut Rig) -> Window {
    let mut window = Window::framed(rig, 0);
    let id = rig.state.space.elements().next().unwrap().id();
    rig.request_ok(Request::Activate { id });
    rig.state.warp_pointer((f64::from(WIDTH / 2), f64::from(HEIGHT / 2)).into());
    window.take_strokes(rig);
    window
}

/// The strokes of the security key's code among `strokes`.
fn code(strokes: Vec<(u32, bool)>) -> Vec<(u32, bool)> {
    strokes.into_iter().filter(|(key, _)| CODE.contains(key)).collect()
}

/// A lock screen, up from `Locker::lock` until it unlocks.
struct Locker {
    connection: Connection,
    queue: EventQueue<Client>,
    client: Client,
    lock: ExtSessionLockV1,
    _shown: (wl_surface::WlSurface, ExtSessionLockSurfaceV1),
}

impl Locker {
    fn lock(rig: &mut Rig) -> Self {
        let connection = Connection::from_socket(rig.locker()).unwrap();
        let mut queue = connection.new_event_queue();
        let qh = queue.handle();
        let mut client = Client { frame: true, ..Client::default() };
        let _registry = connection.display().get_registry(&qh, ());
        Window::roundtrip(rig, &connection, &mut queue, &mut client);
        Window::roundtrip(rig, &connection, &mut queue, &mut client);
        let lock = client.locker.as_ref().unwrap().lock(&qh, ());
        let surface = client.compositor.as_ref().unwrap().create_surface(&qh, ());
        let output = &client.outputs.values().find(|o| o.name == rig.panels[0].name()).unwrap().wl;
        let role = lock.get_lock_surface(&surface, output, &qh, ());
        Window::roundtrip(rig, &connection, &mut queue, &mut client);
        assert!(rig.state.lock.locked());
        client.strokes.clear();
        Self { connection, queue, client, lock, _shown: (surface, role) }
    }

    fn take_strokes(&mut self, rig: &mut Rig) -> Vec<(u32, bool)> {
        Window::roundtrip(rig, &self.connection, &mut self.queue, &mut self.client);
        std::mem::take(&mut self.client.strokes)
    }

    fn unlock(mut self, rig: &mut Rig) {
        self.lock.unlock_and_destroy();
        Window::roundtrip(rig, &self.connection, &mut self.queue, &mut self.client);
        assert!(!rig.state.lock.locked());
    }
}

/// The last touch asked for types, whether or not the key types Enter
/// after its code, and no other does. (Faults: a key set to type no Enter
/// needed one touch more than was asked for, and once a timer ended its
/// touches, an Enter typed by hand soon after went ahead of the code.
/// Touches that came late, all at once, were taken for one.)
#[test]
fn the_last_touch_asked_for_types_at_once_and_no_other() {
    isolated("input_handler::touch_input_tests::security_key_tests::the_last_touch_asked_for_types_at_once_and_no_other", || {
        let mut rig = Rig::start();
        let mut window = window(&mut rig);
        let mut hands = Hands::new(&mut rig);
        for enter in [false, true] {
            for touches in 1..=3 {
                rig.state.settings.security.keys.set_touches(touches);
                hands.now += 10 * SECOND;
                for touch in 1..=2 * touches {
                    hands.touch(&mut rig, enter);
                    // By hand, 50 ms later, for a key that types none.
                    if !enter && touch == 2 * touches {
                        hands.now += 50_000;
                        hands.strokes(&mut rig, false, &[ENTER]);
                    }
                    let mut expected = if touch % touches == 0 { TYPED.to_vec() } else { Vec::new() };
                    if touch % touches == 0 && (enter || touch == 2 * touches) {
                        expected.extend([(ENTER, true), (ENTER, false)]);
                    }
                    assert_eq!(window.take_strokes(&mut rig), expected, "touch {touch} where {touches} type, Enter: {enter}");
                }
                if touches > 1 {
                    for _ in 0..4 {
                        hands.now += 4 * SECOND;
                        hands.touch(&mut rig, enter);
                    }
                    assert_eq!(window.take_strokes(&mut rig), [], "touches seconds apart are no row of {touches}, Enter: {enter}");
                }
            }
            rig.state.settings.security.keys.set_touches(0);
            for _ in 0..4 {
                hands.touch(&mut rig, enter);
            }
            assert_eq!(window.take_strokes(&mut rig), [], "typed with typing off, Enter: {enter}");
        }
    });
}

/// Two touches with something else done between them are no row, and one
/// cut into by it doesn't count. What an agent does meanwhile changes
/// nothing, and a touch that types is typed whole. (Fault: with two
/// touches asked for, a stray touch now and one after a click typed the
/// password into whatever had been clicked.)
#[test]
fn a_key_or_a_click_between_two_touches_starts_the_count_again() {
    isolated("input_handler::touch_input_tests::security_key_tests::a_key_or_a_click_between_two_touches_starts_the_count_again", || {
        let mut rig = Rig::start();
        let mut window = window(&mut rig);
        let mut hands = Hands::new(&mut rig);
        let screen = test_touch_device(3, "panel", "DSI-1");
        rig.add(&screen);
        let keymap = xkb::Keymap::new_from_names(&xkb::Context::new(xkb::CONTEXT_NO_FLAGS), "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).unwrap();
        let program = window.virtual_keyboard(&mut rig, &keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1));
        rig.state.settings.security.keys.set_touches(2);

        type Done<'a> = &'a dyn Fn(&mut Rig, &mut Hands, &mut Window);
        let key: Done<'_> = &|rig, hands, _| hands.strokes(rig, false, &[OTHER]);
        let click: Done<'_> = &|rig, hands, _| {
            for pressed in [true, false] {
                let device = test_device(4, "mouse", DeviceCapability::Pointer);
                rig.state.on_pointer_button::<Threaded>(Ev { time: hands.now, device, data: Button { code: 0x110, pressed } });
            }
        };
        let finger: Done<'_> = &|rig, _, _| {
            rig.down(&screen, None, 0.5, 0.5);
            rig.up(&screen, None);
        };
        let pen_down: Done<'_> = &|rig, _, _| {
            let tablet = test_device(5, "tablet", DeviceCapability::TabletTool);
            for down in [true, false] {
                rig.state.on_tablet_tool_tip::<Threaded>(pen(&tablet, down));
            }
        };
        let agents: Done<'_> = &|rig, _, _| {
            for pressed in [true, false] {
                assert!(rig.state.synthetic_input(SyntheticEvent::Key { key: OTHER, pressed }));
                assert!(rig.state.synthetic_input(SyntheticEvent::Button { button: 0x110, pressed }));
            }
        };
        let programs: Done<'_> = &|rig, _, window| {
            program.key(0, OTHER, 1);
            program.key(0, OTHER, 0);
            window.sync(rig);
        };
        let moved: Done<'_> = &|rig, _, _| rig.state.warp_pointer((f64::from(WIDTH / 2 + 3), f64::from(HEIGHT / 2)).into());
        for (what, done, counts) in [
            ("a key", key, false),
            ("a click", click, false),
            ("a finger", finger, false),
            ("a pen", pen_down, false),
            ("an agent's key and click", agents, true),
            ("a program's key", programs, true),
            ("the pointer moving", moved, true),
        ] {
            // Between two touches: the second types only if it still counts.
            hands.now += 10 * SECOND;
            hands.touch(&mut rig, true);
            done(&mut rig, &mut hands, &mut window);
            hands.touch(&mut rig, true);
            let second = !code(window.take_strokes(&mut rig)).is_empty();
            hands.touch(&mut rig, true);
            let third = !code(window.take_strokes(&mut rig)).is_empty();
            assert_eq!((second, third), (counts, !counts), "{what} between two touches");

            // In the middle of the first, which then isn't one of two.
            hands.now += 10 * SECOND;
            for (n, at) in CODE.into_iter().enumerate() {
                hands.strokes(&mut rig, true, &[at]);
                if n == 0 {
                    done(&mut rig, &mut hands, &mut window);
                }
            }
            hands.touch(&mut rig, false);
            assert_eq!(!code(window.take_strokes(&mut rig)).is_empty(), counts, "{what} during a touch that types nothing");

            // In the middle of one that types.
            rig.state.settings.security.keys.set_touches(1);
            hands.now += 10 * SECOND;
            for at in CODE {
                hands.strokes(&mut rig, true, &[at]);
                done(&mut rig, &mut hands, &mut window);
            }
            assert_eq!(code(window.take_strokes(&mut rig)), TYPED, "{what} during a touch that types");
            rig.state.settings.security.keys.set_touches(2);
        }
    });
}

/// A touch types into the lock screen as into a window, and into no window
/// behind it. One is never split between the two, nor are the touches of
/// one row. (Faults: a touch as the screen locked typed the end of a
/// password into the lock screen, a wrong password there. One as it
/// unlocked typed it into the app in front.)
#[test]
fn a_touch_types_on_the_lock_screen_and_never_on_both_sides_of_it() {
    isolated("input_handler::touch_input_tests::security_key_tests::a_touch_types_on_the_lock_screen_and_never_on_both_sides_of_it", || {
        let mut rig = Rig::start();
        let mut window = window(&mut rig);
        let mut hands = Hands::new(&mut rig);
        let down = |rig: &Rig| rig.state.seat.get_keyboard().unwrap().pressed_keys().len();
        let presses = |strokes: Vec<(u32, bool)>| strokes.into_iter().filter(|(_, pressed)| *pressed).collect::<Vec<_>>();

        rig.state.settings.security.keys.set_touches(1);
        let mut locker = Locker::lock(&mut rig);
        hands.touch(&mut rig, false);
        assert_eq!(locker.take_strokes(&mut rig), TYPED, "the lock screen didn't get the touch");
        assert_eq!(window.take_strokes(&mut rig), [], "a window behind the lock screen got the touch");
        locker.unlock(&mut rig);

        // One touch, on both sides of the lock and then of the unlock.
        hands.now += SECOND;
        hands.key(&mut rig, true, CODE[0], true);
        assert_eq!(window.take_strokes(&mut rig), [(CODE[0], true)]);
        let mut locker = Locker::lock(&mut rig);
        let rest = |rig: &mut Rig, hands: &mut Hands| {
            hands.key(rig, true, CODE[0], false);
            hands.strokes(rig, true, &[CODE[1], ENTER]);
        };
        rest(&mut rig, &mut hands);
        assert_eq!(presses(locker.take_strokes(&mut rig)), [], "the rest of a touch went to the lock screen");
        assert_eq!((presses(window.take_strokes(&mut rig)), down(&rig)), (vec![], 0), "and a window behind it");
        hands.now += SECOND;
        hands.key(&mut rig, true, CODE[0], true);
        assert_eq!(locker.take_strokes(&mut rig), [(CODE[0], true)], "the next touch types");
        locker.unlock(&mut rig);
        rest(&mut rig, &mut hands);
        assert_eq!((presses(window.take_strokes(&mut rig)), down(&rig)), (vec![], 0), "the rest of a touch went to the app in front");

        // Two touches, one on each side.
        rig.state.settings.security.keys.set_touches(2);
        hands.touch(&mut rig, true);
        let mut locker = Locker::lock(&mut rig);
        hands.touch(&mut rig, true);
        assert_eq!(locker.take_strokes(&mut rig), [], "a touch before the lock counted after it");
        locker.unlock(&mut rig);
        hands.touch(&mut rig, true);
        assert_eq!(window.take_strokes(&mut rig), [], "a touch on the lock screen counted after it");
    });
}
