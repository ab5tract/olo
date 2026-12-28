//! Cursor motion uses the pane's own colours and at most six quads.
//! The live cursor always stays over the cell that accepts input.

use super::{Bounds, Hsla, Metrics, Painter, Rgb, hsla, point, px, size};
use crate::settings::CursorEffect;
use std::{cell::Cell, time::Duration};

type Position = (u16, u16);

/// The last visible caret in one window. Unfocused panes never replace it.
#[derive(Default)]
pub struct FocusTrail(Cell<Option<(u64, (f32, f32))>>);

impl FocusTrail {
    pub(super) fn clear(&self) {
        self.0.set(None);
    }

    pub(super) fn arrival(&self, owner: u64, at: Position, origin: (f32, f32), cell: (f32, f32)) -> Option<(f32, f32)> {
        let position = (origin.0 + f32::from(at.0) * cell.0, origin.1 + f32::from(at.1) * cell.1);
        let (old, from) = self.0.replace(Some((owner, position)))?;
        (old != owner && from != position).then(|| ((from.0 - origin.0) / cell.0, (from.1 - origin.1) / cell.1))
    }
}

#[derive(Default)]
pub(super) struct Track(Cell<Option<Motion>>);

#[derive(Clone, Copy)]
struct Motion {
    owner: u64,
    from: (f32, f32),
    to: Position,
    since: Duration,
    effect: CursorEffect,
}

pub(super) struct Step {
    movement: Motion,
    elapsed: f32,
}

impl Track {
    pub(super) fn step(&self, now: Duration, owner: u64, at: Option<Position>, choice: Option<(CursorEffect, Duration)>, arrival: Option<(f32, f32)>) -> Option<Step> {
        let Some((to, (effect, duration))) = at.zip(choice).filter(|(_, (_, duration))| !duration.is_zero()) else {
            self.0.set(None);
            return None;
        };
        let previous = self.0.get().filter(|last| last.owner == owner && last.effect == effect);
        let cell = |(x, y): Position| (f32::from(x), f32::from(y));
        let movement = match (arrival, previous) {
            (None, Some(last)) if last.to == to => last,
            (from, last) => Motion { owner, from: from.unwrap_or_else(|| cell(last.map_or(to, |last| last.to))), to, since: now, effect },
        };
        self.0.set(Some(movement));
        let elapsed = now.saturating_sub(movement.since);
        if movement.from == cell(to) || elapsed >= duration {
            return None;
        }
        Some(Step { movement, elapsed: elapsed.as_secs_f32() / duration.as_secs_f32() })
    }
}

impl Step {
    pub(super) fn paint(&self, g: &mut Painter, origin: (f32, f32), m: &Metrics, cursor: Hsla, palette: &[Rgb; 16]) {
        let snap = |value: f32| (value * m.scale).round() / m.scale;
        let (cw, ch) = m.cell;
        self.marks(cursor, palette, |x, y, w, h, colour| {
            let left = snap(origin.0 + (x - w * 0.5) * cw);
            let top = snap(origin.1 + (y - h * 0.5) * ch);
            let width = snap(w * cw).max(1.0 / m.scale);
            let height = snap(h * ch).max(1.0 / m.scale);
            let bounds = Bounds::new(point(px(left), px(top)), size(px(width), px(height)));
            g.paint_quad(olo_kit::fill(bounds, colour).corner_radii(px(width.min(height) * 0.35)));
        });
        g.paint_again_within(0.0);
    }

    fn marks(&self, cursor: Hsla, palette: &[Rgb; 16], mut draw: impl FnMut(f32, f32, f32, f32, Hsla)) {
        use CursorEffect::*;
        let Motion { from, to, effect, .. } = self.movement;
        let t = self.elapsed;
        let fade = 1.0 - t;
        let (x, y) = (f32::from(to.0) + 0.5, f32::from(to.1) + 0.5);
        let (dx, dy) = (from.0 - f32::from(to.0), from.1 - f32::from(to.1));
        // A wrap or jump across the screen leaves a short trail too.
        let length = (dx.abs().max(dy.abs()) / 3.0).max(1.0);
        let (dx, dy) = (dx / length, dy / length);
        match effect {
            Warp => draw(x + dx * fade * fade, y + dy * fade * fade, fade, 1.0, cursor.opacity(0.42 * fade)),
            Sweep => draw(x + t - 0.5, y, 0.23, 1.0, cursor.opacity(0.65 * fade)),
            BlazeNoTrail => draw(x, y - 0.25 * t, 1.0 + t, 1.0 + 0.5 * t, hsla(palette[3]).opacity(0.45 * fade)),
            Frozen => draw(x + dx, y + dy, 0.9, fade, hsla(palette[14]).opacity(0.45 * fade)),
            Comet | Blaze | BlazeTapered | Rainbow | Gradient => {
                for (i, hue) in [1, 3, 2, 6, 4, 5].into_iter().enumerate() {
                    let distance = (i + 1) as f32 / 6.0;
                    let tail = 1.0 - distance * 0.8;
                    let (w, h, colour) = match effect {
                        Comet => (0.7 * tail, 0.35 * tail, cursor),
                        Blaze | BlazeTapered => (0.45, if effect == Blaze { 0.8 } else { tail }, hsla(palette[if i < 3 { 11 } else { 9 }])),
                        Rainbow => (0.4, 0.55, hsla(palette[hue])),
                        _ => (0.45, 0.75, cursor.blend(hsla(palette[6]).alpha(distance))),
                    };
                    draw(x + dx * fade * distance, y + dy * fade * distance, w, h, colour.opacity(0.5 * tail * fade));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CursorEffect::*;

    #[test]
    fn motion_runs_only_after_a_move_and_stops_on_blur_or_replacement() {
        let track = Track::default();
        let ms = Duration::from_millis;
        let choice = Some((Warp, ms(100)));
        assert!(track.step(ms(0), 1, Some((1, 1)), choice, None).is_none());
        assert!(track.step(ms(1), 1, Some((2, 1)), choice, None).is_some());
        assert!(track.step(ms(100), 1, Some((2, 1)), choice, None).is_some());
        assert!(track.step(ms(101), 1, Some((2, 1)), choice, None).is_none());
        assert!(track.step(ms(110), 1, None, choice, None).is_none());
        assert!(track.step(ms(120), 1, Some((9, 2)), choice, None).is_none());
        assert!(track.step(ms(130), 2, Some((8, 2)), choice, None).is_none());
        assert!(track.step(ms(140), 2, Some((7, 2)), None, None).is_none());
        assert!(track.step(ms(150), 2, Some((6, 2)), Some((Warp, Duration::ZERO)), None).is_none());
    }

    #[test]
    fn returning_to_a_stationary_pane_draws_one_trail_then_stops() {
        let trail = FocusTrail::default();
        let (left, right) = (Track::default(), Track::default());
        let ms = Duration::from_millis;
        let enter = |track: &Track, at, id, x| {
            let caret = (0, 0);
            let from = trail.arrival(id, caret, (x, 0.), (8., 16.));
            track.step(ms(at), id, Some(caret), Some((Sweep, ms(100))), from)
        };
        assert!(enter(&left, 0, 1, 0.).is_none());
        assert!(enter(&right, 5000, 2, 160.).is_some());
        assert!(enter(&right, 5100, 2, 160.).is_none());
        assert!(enter(&left, 8000, 1, 0.).is_some());
        assert!(enter(&left, 8100, 1, 0.).is_none());
        trail.clear();
        assert!(enter(&right, 12000, 2, 160.).is_none());
    }

    #[test]
    fn every_effect_stays_near_the_new_cell_after_long_jumps() {
        for effect in [Warp, Sweep, Comet, Blaze, BlazeTapered, BlazeNoTrail, Rainbow, Gradient, Frozen] {
            let movement = Motion { owner: 1, from: (f32::from(u16::MAX), 0.), to: (2, 200), since: Duration::ZERO, effect };
            let mut count = 0;
            let palette = [Rgb::new(0, 0, 0); 16];
            Step { movement, elapsed: 0.3 }.marks(hsla(palette[0]), &palette, |x, y, w, h, colour| {
                count += 1;
                assert!((x - 2.5).abs() <= 3.0 && (y - 200.5).abs() <= 3.0);
                assert!(w > 0.0 && h > 0.0 && colour.a > 0.0 && colour.a < 1.0);
            });
            assert!((1..=6).contains(&count));
        }
    }
}
