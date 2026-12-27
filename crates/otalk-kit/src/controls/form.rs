//! Measure each control row and each status in a scrolling form. The
//! form and its status keep their positions among the list's children.
mod stops;

use super::*;
use olo_kit::{Bounds, FocusHandle, Pixels};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use stops::Stops;

#[derive(Default)]
struct Row {
    index: usize,
    span: Option<(f32, f32)>,
    focus: FocusHandle,
}

#[derive(Default)]
pub(super) struct Form {
    rows: HashMap<String, Row>,
    page: RefCell<Option<Rc<Page>>>,
    anchor: Rc<Cell<Option<Anchor>>>,
}

#[derive(Clone, Copy)]
enum Anchor {
    Row(usize),
    Bottom,
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    origin: i32,
    height: i32,
    content: i32,
    scale: f32,
}

impl Size {
    fn read(handle: &ScrollHandle, count: usize, scale: f32) -> Self {
        let device = |y: Pixels| (f32::from(y) * scale).round() as i32;
        // Any extra space after the last item is a separate child.
        let content = handle.bounds_for_item(count - 1).map_or(0, |b| device(b.bottom()));
        Self { origin: device(handle.bounds().top()), height: device(handle.bounds().size.height), content, scale }
    }

    fn pixels(self, y: f32) -> i32 {
        (y * self.scale).round() as i32
    }

    // A sibling can move the list and remove a row from it in the
    // same frame. The remaining rows can keep their window bounds.
    fn local(self, top: f32, bottom: f32) -> (i32, i32) {
        (self.pixels(top) - self.origin, self.pixels(bottom) - self.origin)
    }
}

struct Page {
    size: Size,
    stops: Stops,
}

impl Page {
    fn cut(&self, y: Pixels) -> i32 {
        self.stops.cut(self.size.pixels(-f32::from(y)))
    }

    fn anchor(&self, y: Pixels) -> Option<Anchor> {
        let i = self.stops.starts.binary_search(&self.size.pixels(-f32::from(y))).ok()?;
        Some(if i + 1 == self.stops.starts.len() { Anchor::Bottom } else { Anchor::Row(i) })
    }

    fn show(&self, row: &Row, handle: &ScrollHandle, cx: &mut Cx<Window>) {
        let Some((top, bottom)) = row.span else { return };
        let at = handle.offset();
        let span = self.size.local(top, bottom);
        if let Some(next) = self.stops.reveal(self.size.pixels(-f32::from(at.y)), self.size.height, span) {
            handle.set_offset_once_laid_out(cx, point(at.x, px(-(next as f32) / self.size.scale)));
        }
    }
}

impl Form {
    pub(super) fn sync(&mut self, list: &Node) {
        let mut count = 0;
        let same = layout::form_rows(list).all(|n| {
            let matches = self.rows.get(&n.key).is_some_and(|row| row.index == count);
            count += 1;
            matches
        });
        if same && count == self.rows.len() {
            return;
        }
        self.rows = layout::form_rows(list)
            .enumerate()
            .map(|(index, node)| {
                let (key, mut row) = self.rows.remove_entry(&node.key).unwrap_or_else(|| (node.key.clone(), Row::default()));
                row.index = index;
                (key, row)
            })
            .collect();
        self.page.get_mut().take();
        self.anchor.set(None);
    }

    pub(super) fn draw(&self, scroller: &Scroller, count: usize, scroll: ScrollView, cx: &mut Cx<Window>) -> (ScrollView, f32) {
        let handle = &scroller.handle;
        let size = Size::read(handle, count, cx.scale_factor());
        let mut saved = self.page.borrow_mut();
        if scroller.pending.get().is_some() || saved.as_ref().is_none_or(|p| p.size != size) {
            let mut spans = vec![(0, 0); self.rows.len()];
            for r in self.rows.values() {
                if let Some((top, bottom)) = r.span {
                    spans[r.index] = size.local(top, bottom);
                }
            }
            let stops = Stops::new(size.height, size.content, &spans);
            handle.wheel_row_starts(stops.starts.clone());
            let page = Rc::new(Page { size, stops });
            // The first layout has no spacer after the last row. Apply
            // the saved position again when the whole range is known.
            let pending = if scroller.pending.get().is_some() && size.height > 0 && self.rows.values().all(|row| row.span.is_some()) { scroller.pending.take() } else { None };
            if let Some(row) = self.rows.values().find(|r| r.focus.contains_focused(cx)) {
                page.show(row, handle, cx);
            } else if let Some(at) = pending {
                scroller.position_list(at, cx);
            } else if let Some(anchor) = self.anchor.get()
                && !page.stops.starts.is_empty()
            {
                // Layout can clamp the old offset before the new bottom
                // spacer is measured. Restore only an exact row stop.
                let i = match anchor {
                    Anchor::Row(i) => i.min(page.stops.starts.len() - 1),
                    Anchor::Bottom => page.stops.starts.len() - 1,
                };
                let mut at = handle.offset();
                at.y = px(-(page.stops.starts[i] as f32) / size.scale);
                handle.set_offset_once_laid_out(cx, at);
            }
            *saved = Some(page);
        }
        let page = saved.as_ref().unwrap().clone();
        let tail = page.stops.extra as f32 / size.scale;
        let cut = page.cut(handle.offset().y);
        let handle = handle.clone();
        let anchor = self.anchor.clone();
        let scroll = scroll.clip_bottom(cut as f32 / size.scale).on_scroll(move |at, cx| {
            let resized = Size::read(&handle, count, cx.scale_factor()) != size;
            if !resized {
                anchor.set(page.anchor(at.y));
            }
            if resized || page.cut(at.y) != cut {
                cx.invalidate_owner();
            }
        });
        (scroll, tail)
    }
}

impl Controls {
    pub(super) fn form_row(&self, item: Element, list: &str, row: &Node, cx: &mut Cx<Window>) -> Element {
        let Some(field) = self.scroll[list].form.as_ref().and_then(|form| form.rows.get(&row.key)) else { return item };
        let keys = Rc::new((list.to_owned(), row.key.clone()));
        let focus = keys.clone();
        item.with_focus_handle(&field.focus)
            .on_focus_changed(cx.listener(move |w: &mut Window, focused: &bool, cx| {
                if *focused
                    && let Some(scroll) = w.controls.scroll.get(&focus.0)
                    && let Some(form) = &scroll.form
                    && let Some(row) = form.rows.get(&focus.1)
                    && let Some(page) = form.page.borrow().as_ref()
                {
                    page.show(row, &scroll.handle, cx);
                }
            }))
            .on_layout_bounds_changed(cx.listener(move |w: &mut Window, b: &Bounds<Pixels>, cx| {
                let Some(scroll) = w.controls.scroll.get_mut(&keys.0) else { return };
                let Some(form) = &mut scroll.form else { return };
                let Some(row) = form.rows.get_mut(&keys.1) else { return };
                let span = (f32::from(b.top()), f32::from(b.bottom()));
                if row.span.replace(span) != Some(span) {
                    form.page.get_mut().take();
                    cx.invalidate();
                }
            }))
    }
}
