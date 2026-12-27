//! A security key's typing (a YubiKey's one-time code, or the password
//! someone keeps there: a touch types it through a USB keyboard of its
//! own) is taken here and passed to nobody, so a stray touch types nothing
//! where it lands. When a password window waits for the key, a touch goes
//! to it instead (FIDO2's user presence, `olo_fido`) and types nothing at
//! all. As many touches in a row as are asked for (each within `ROW` of
//! the last; `SecurityKeySettings::touches`, three unless fewer are
//! chosen) type what the last of them holds into the focused window, or
//! the lock screen, as the key would have. A key is told from a keyboard
//! by the device (`olo_protocol::keyboards::security_key`), never by
//! timing or the text.
//!
//! Whether a touch types is settled at its first key, and then each key
//! goes on as it comes. Nothing waits for the touch to end: a key set to
//! type no Enter doesn't say when it does, and an Enter typed by hand
//! would get ahead of a code still held back. The times are the events'
//! own, so a busy app_server doesn't run two touches together.

use std::time::Duration;

use smithay::backend::input::InputTime;

/// Touches this close together are in a row.
pub const ROW: Duration = Duration::from_secs(3);
/// A key's characters come milliseconds apart: one that comes after a
/// longer pause is another touch's.
const PAUSE: Duration = Duration::from_millis(400);
const KEY_ENTER: u32 = 28;
const KEY_KPENTER: u32 = 96;

/// The touches seen, and the one going on.
#[derive(Default, Debug)]
pub struct Taps {
    /// How many touches in this row have typed nothing so far.
    row: u8,
    /// The touch going on. One that ended with no Enter stays here until
    /// the next key.
    touch: Option<Touch>,
    /// When the last key came, in microseconds.
    last: u64,
    /// The keys down that went through.
    down: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Touch {
    /// Its keys go through.
    Types,
    /// They don't, and it is one more of its row once it ends.
    Counts,
    /// They don't, and it is none of a row: something came in between.
    Dropped,
}

impl Taps {
    /// Whether a security key's `key`, pressed or let go of at `time`, goes
    /// through, where `touches` in a row type (0: none ever do).
    pub fn feed(&mut self, key: u32, pressed: bool, time: InputTime, touches: u8) -> bool {
        let since = Duration::from_micros(time.micros().saturating_sub(self.last));
        self.last = time.micros();
        let went = self.down.iter().position(|&down| down == key).map(|at| self.down.swap_remove(at)).is_some();
        if !pressed {
            if matches!(key, KEY_ENTER | KEY_KPENTER) {
                self.ended();
            }
            // (Whatever became of its touch since: a key let through stays
            // down until it is let go of.)
            return went;
        }
        if since > PAUSE {
            self.ended();
        }
        if self.touch.is_none() {
            if since > ROW {
                self.row = 0;
            }
            let types = touches > 0 && self.row.saturating_add(1) >= touches;
            tracing::info!(before = self.row, types, "a security key's touch");
            self.touch = Some(if types { Touch::Types } else { Touch::Counts });
            if types {
                self.row = 0;
            }
        }
        let types = self.touch == Some(Touch::Types);
        if types {
            self.down.push(key);
        }
        types
    }

    fn ended(&mut self) {
        if self.touch.take() == Some(Touch::Counts) {
            self.row = self.row.saturating_add(1);
        }
    }

    /// A key, a click, a finger or a pen of the person's: the touches before
    /// it are no row with the ones after. One that types goes on typing.
    pub fn interrupted(&mut self) {
        self.row = 0;
        if self.touch == Some(Touch::Counts) {
            self.touch = Some(Touch::Dropped);
        }
    }

    /// The screen locks or unlocks: what is left of a touch would land on
    /// the other side of it.
    pub fn stopped(&mut self) {
        self.row = 0;
        if self.touch.is_some() {
            self.touch = Some(Touch::Dropped);
        }
    }
}
