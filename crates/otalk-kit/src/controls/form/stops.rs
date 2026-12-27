//! Scroll offsets and row edges in whole device pixels. A row starts at
//! its caption and ends below its last control.
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Stops {
    pub(super) starts: Arc<[i32]>,
    pub(super) extra: i32,
    cuts: Vec<i32>,
}

impl Stops {
    pub(super) fn new(height: i32, content: i32, rows: &[(i32, i32)]) -> Self {
        // With a missing measurement or a row taller than the viewport,
        // leave every part reachable through ordinary pixel scrolling.
        if height <= 0
            || content <= height
            || rows.first().is_none_or(|r| r.1 > height)
            || rows.last().is_none_or(|r| r.1 > content || r.0 < content - height)
            || rows.iter().any(|&(top, bottom)| top < 0 || bottom <= top || bottom - top > height)
            || rows.windows(2).any(|pair| pair[0].1 > pair[1].0)
        {
            return Self::default();
        }
        let mut starts = Vec::new();
        let mut cuts = Vec::new();
        let mut after = 0;
        for (i, &(top, _)) in rows.iter().enumerate() {
            // Preserve any inset before the first control.
            let start = if i == 0 { 0 } else { top };
            let end = start.saturating_add(height);
            while rows.get(after).is_some_and(|r| r.1 <= end) {
                after += 1;
            }
            starts.push(start);
            cuts.push(if rows.get(after).is_some_and(|r| r.0 < end) { end - rows[after - 1].1 } else { 0 });
            if end >= content {
                // Stop as soon as the final row fits. Padding makes that
                // start the true bottom of the scrollbar’s range.
                return Self { starts: starts.into(), cuts, extra: end - content };
            }
        }
        Self::default()
    }

    pub(super) fn cut(&self, at: i32) -> i32 {
        self.starts.binary_search(&at).map_or(0, |i| self.cuts[i])
    }

    pub(super) fn reveal(&self, at: i32, height: i32, (top, bottom): (i32, i32)) -> Option<i32> {
        // The row fits at any offset from bottom - height through top.
        // Stay near the old position and leave no partial row above it.
        let first = bottom - height;
        if first > top {
            // A tall row cannot fit. Moving to its top could hide the
            // very field under the pointer.
            return None;
        }
        let target = at.max(first).min(top);
        let i = self.starts.partition_point(|&y| y < target);
        let nearby = &self.starts[i.saturating_sub(1)..(i + 1).min(self.starts.len())];
        let start = nearby.iter().copied().filter(|&y| first <= y && y <= top).min_by_key(|&y| y.abs_diff(target)).unwrap_or(target);
        (start != at).then_some(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_status_row_can_reach_the_top() {
        let page = Stops::new(51, 156, &[(0, 38), (44, 82), (88, 126), (132, 156)]);
        assert_eq!(&*page.starts, &[0, 44, 88, 132]);
        assert_eq!(page.extra, 27);
        assert_eq!(page.cut(0), 13);
        assert_eq!(page.cut(44), 13);
        assert_eq!(page.cut(45), 0);
        assert_eq!(page.cut(132), 0);
        assert_eq!(page.reveal(0, 51, (44, 82)), Some(44));
        assert_eq!(page.reveal(132, 51, (88, 126)), Some(88));
    }

    #[test]
    fn a_wrapped_row_changes_the_cut_only_at_its_own_stop() {
        let page = Stops::new(64, 154, &[(0, 38), (44, 104), (110, 126), (132, 154)]);
        assert_eq!(&*page.starts, &[0, 44, 110]);
        assert_eq!(page.cut(0), 26);
        assert_eq!(page.cut(44), 0);
        assert_eq!(page.reveal(44, 64, (44, 104)), None);
        assert_eq!(page.reveal(44, 64, (132, 154)), Some(110));
        assert_eq!(page.reveal(110, 64, (0, 38)), Some(0));
    }

    #[test]
    fn resizing_can_clamp_the_old_offset_between_two_rows() {
        let rows = [(0, 38), (44, 82), (88, 126), (132, 156)];
        let before = Stops::new(51, 156, &rows);
        let next = Stops::new(105, 156, &rows);
        // Layout can clamp the offset before measuring the new spacer.
        let clamped = 156 + before.extra - 105;
        assert_eq!(clamped, 78);
        assert_eq!(next.reveal(clamped, 105, rows[2]), Some(88));
        assert_eq!(next.reveal(45, 105, rows[2]), Some(44));
        assert_eq!(next.reveal(44, 105, rows[2]), None);
    }

    #[test]
    fn a_tall_or_unmeasured_row_leaves_the_track_free() {
        for rows in [&[(0, 24), (30, 100)][..], &[(0, 24), (0, 0)], &[(0, 24), (20, 60)], &[]] {
            let page = Stops::new(52, 100, rows);
            assert!(page.starts.is_empty());
            assert_eq!(page.extra, 0);
            assert_eq!(page.cut(0), 0);
        }
        let page = Stops::new(160, 100, &[(0, 24), (30, 100)]);
        assert!(page.starts.is_empty());
        assert_eq!(page.extra, 0);
    }
}
