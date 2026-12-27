//! A security key's typing (a YubiKey's one-time code, or the password
//! someone keeps there: a touch types it through a USB keyboard of its
//! own) is taken here and passed to nobody, so a stray touch types nothing
//! where it lands. When a password window waits for the key, a touch goes
//! to it instead (FIDO2's user presence, `olo_fido`) and types nothing at
//! all. As many touches in a row as are asked for (each within `ROW` of
//! the last; `SecurityKeySettings::touches`, three unless fewer are
//! chosen) type what the last of them did into the focused window, or the
//! lock screen, as the key would have. A key is told from a keyboard by
//! the device (`olo_protocol::keyboards::security_key`), never by timing
//! or the text.

use std::time::{Duration, Instant};

use smithay::{
    backend::input::InputTime,
    reexports::calloop::timer::{TimeoutAction, Timer},
};

use crate::state::{AnvilState, Backend};

/// Touches this close together are in a row.
pub const ROW: Duration = Duration::from_secs(3);
/// A key's characters come milliseconds apart: a pause this long ends a
/// touch (a key set to type no Enter after it).
const PAUSE: Duration = Duration::from_millis(400);
const KEY_ENTER: u32 = 28;
const KEY_KPENTER: u32 = 96;

/// The touches seen, and the one being typed.
#[derive(Default, Debug)]
pub struct Taps {
    /// The keys of the touch being typed: (code, pressed).
    keys: Vec<(u32, bool)>,
    last: Option<Instant>,
    /// When each touch in this row ended.
    row: Vec<Instant>,
    /// A timer runs for the pause that ends the touch being typed.
    timed: bool,
}

impl Taps {
    /// A key from a security key at `now`: the keys of a touch to type
    /// into the focused window, once `touches` in a row have ended (0:
    /// never); otherwise nothing.
    pub fn feed(&mut self, key: u32, pressed: bool, now: Instant, touches: u8) -> Option<Vec<(u32, bool)>> {
        // A pause: what came before was a touch of its own.
        let mut out = self.paused(now, touches);
        if !pressed && !self.down().contains(&key) {
            // Let go of after its touch ended, which let go of it too.
            return out;
        }
        self.last = Some(now);
        self.keys.push((key, pressed));
        if matches!(key, KEY_ENTER | KEY_KPENTER) && !pressed {
            out = self.touched(now, touches).or(out);
        }
        out
    }

    /// When the touch being typed ends, if no more of it comes.
    pub fn ends(&self) -> Option<Instant> {
        self.last.filter(|_| !self.keys.is_empty()).map(|last| last + PAUSE)
    }

    /// What to type, as [`Self::feed`], if the touch being typed has ended
    /// by `now` with a pause.
    pub fn paused(&mut self, now: Instant, touches: u8) -> Option<Vec<(u32, bool)>> {
        self.ends().filter(|&end| now >= end)?;
        self.touched(self.last.unwrap_or(now), touches)
    }

    /// The keys of the touch being typed that are still down.
    fn down(&self) -> Vec<u32> {
        let mut down = Vec::new();
        for &(key, pressed) in &self.keys {
            down.retain(|&k| k != key);
            if pressed {
                down.push(key);
            }
        }
        down
    }

    /// A touch ended at `at`.
    fn touched(&mut self, at: Instant, touches: u8) -> Option<Vec<(u32, bool)>> {
        // Every key let go that it pressed (one cut short by a pause
        // mustn't leave one down).
        let down = self.down();
        let mut keys = std::mem::take(&mut self.keys);
        keys.extend(down.into_iter().rev().map(|key| (key, false)));
        if self.row.last().is_some_and(|&l| at.duration_since(l) > ROW) {
            self.row.clear();
        }
        self.row.push(at);
        let types = touches > 0 && self.row.len() >= usize::from(touches);
        tracing::info!(touches = self.row.len(), types, "a security key's touch");
        if !types {
            return None;
        }
        self.row.clear();
        Some(keys)
    }
}

impl<BackendData: Backend + 'static> AnvilState<BackendData> {
    /// A key from a security key: kept until its touch ends, and typed
    /// then if that touch was the last asked for.
    pub(crate) fn security_key_typed(&mut self, key: u32, pressed: bool) {
        let touches = self.settings.security.keys.touches();
        let keys = self.security_key_taps.feed(key, pressed, Instant::now(), touches);
        self.type_touch(keys);
        if self.security_key_taps.timed || self.security_key_taps.ends().is_none() {
            return;
        }
        // Not every key types Enter: a touch that ends without one ends at
        // a pause, which nothing else would notice until the next touch.
        let timer = self.handle.insert_source(Timer::from_duration(PAUSE), |_, _, state| {
            let touches = state.settings.security.keys.touches();
            let keys = state.security_key_taps.paused(Instant::now(), touches);
            state.type_touch(keys);
            match state.security_key_taps.ends() {
                Some(end) => TimeoutAction::ToInstant(end),
                None => {
                    state.security_key_taps.timed = false;
                    TimeoutAction::Drop
                }
            }
        });
        self.security_key_taps.timed = timer.is_ok();
    }

    fn type_touch(&mut self, keys: Option<Vec<(u32, bool)>>) {
        let time = InputTime::now();
        for (key, pressed) in keys.into_iter().flatten() {
            let _ = self.physical_key(key, pressed, time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A touch: a few letters, pressed and let go, and Enter unless the
    /// key is set to type none.
    fn touch(taps: &mut Taps, at: Instant, touches: u8, enter: bool) -> Option<Vec<(u32, bool)>> {
        let mut out = None;
        for (i, k) in [46u32, 48, 32, 18, KEY_ENTER].into_iter().take(if enter { 5 } else { 4 }).enumerate() {
            let t = at + Duration::from_millis(i as u64 * 8);
            for pressed in [true, false] {
                if let Some(keys) = taps.feed(k, pressed, t + Duration::from_millis(if pressed { 0 } else { 4 }), touches) {
                    out = Some(keys);
                }
            }
        }
        out
    }

    #[test]
    fn the_last_touch_asked_for_types_and_the_row_starts_again() {
        for touches in 1..=3 {
            let (mut t, now) = (Taps::default(), Instant::now());
            for row in 0..2 {
                for n in 1..=touches {
                    let at = now + Duration::from_secs(u64::from(row * touches + n));
                    let typed = touch(&mut t, at, touches, true);
                    assert_eq!(typed.is_some(), n == touches, "touch {n} of {touches}");
                    if let Some(keys) = typed {
                        assert_eq!(keys.len(), 10);
                        assert_eq!(keys.last(), Some(&(KEY_ENTER, false)));
                    }
                }
            }
        }
    }

    #[test]
    fn touches_too_far_apart_are_no_row() {
        for touches in [2, 3] {
            let (mut t, now) = (Taps::default(), Instant::now());
            for i in 0..4 {
                assert!(touch(&mut t, now + Duration::from_secs(i * 5), touches, true).is_none());
            }
        }
    }

    #[test]
    fn never_types_nothing() {
        let (mut t, now) = (Taps::default(), Instant::now());
        for i in 0..4 {
            let at = now + Duration::from_secs(i);
            assert!(touch(&mut t, at, 0, i % 2 == 0).is_none());
            assert!(t.paused(at + PAUSE * 2, 0).is_none());
        }
    }

    /// A key set to type no Enter needed one touch more than was asked for,
    /// whose first character ended the last.
    #[test]
    fn a_touch_without_enter_ends_at_a_pause() {
        for touches in 1..=3 {
            let (mut t, now) = (Taps::default(), Instant::now());
            for n in 1..=touches {
                assert!(touch(&mut t, now + Duration::from_secs(n.into()), touches, false).is_none());
                let end = t.ends().expect("the touch is being typed");
                assert!(t.paused(end - Duration::from_millis(1), touches).is_none());
                let typed = t.paused(end, touches);
                assert_eq!(typed.is_some_and(|keys| keys.len() == 8), n == touches, "touch {n} of {touches}");
                assert!(t.ends().is_none());
            }
        }
    }

    #[test]
    fn a_key_down_at_the_pause_is_let_go_once() {
        let (mut t, now) = (Taps::default(), Instant::now());
        assert!(t.feed(42, true, now, 1).is_none());
        assert!(t.feed(46, true, now, 1).is_none());
        assert_eq!(t.paused(now + PAUSE, 1).unwrap(), [(42, true), (46, true), (46, false), (42, false)]);
        for key in [46, 42] {
            assert!(t.feed(key, false, now + PAUSE * 2, 1).is_none());
        }
        assert!(t.ends().is_none(), "letting go of them was taken for a touch");
    }
}
