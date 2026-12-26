//! Scroll geometry for Rows and Table. Only explicitly sized rows and
//! columns need offsets. A million equal rows use two numbers.

use std::{cell::Cell, ops::Range, rc::Rc};

use olo_kit::{
    Bounds, Cx, Element, InteractiveElement as _, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, ScrollHandle, Styled as _,
    canvas, div, metrics, px, style, theme,
    widgets::{SCROLL_BAR, ScrollView},
};
use otalk_runtime::Node;
use serde_json::json;

use crate::{
    bridge::Window,
    controls::{Props as _, title},
};

struct Axis {
    ends: Vec<f32>,
    step: f32,
    count: usize,
}

impl Axis {
    fn new(n: &Node, count: &str, sizes: &str, step: f32) -> Self {
        let count = n.usize(count);
        let mut end = 0.0;
        let ends = n
            .props
            .get(sizes)
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .take(count)
            .map(|v| {
                end += v.as_f64().map_or(step, |x| x.clamp(1.0, 1_000_000.0) as f32);
                end
            })
            .collect();
        Self { ends, step: step.max(1.0), count }
    }

    fn at(&self, n: usize) -> f32 {
        if n == 0 {
            return 0.0;
        }
        self.ends.get(n - 1).copied().unwrap_or_else(|| self.ends.last().copied().unwrap_or_default() + (n - self.ends.len()) as f32 * self.step)
    }

    fn extent(&self) -> f32 {
        self.at(self.count)
    }

    fn width(&self, n: usize) -> f32 {
        self.at(n.saturating_add(1)) - self.at(n)
    }

    fn index(&self, offset: f32) -> usize {
        let last = self.ends.last().copied().unwrap_or_default();
        if offset < last { self.ends.partition_point(|end| *end <= offset) } else { self.ends.len().saturating_add(((offset - last) / self.step).max(0.0) as usize) }
    }

    fn visible(&self, offset: f32, room: f32) -> Range<usize> {
        // Advance in blocks. Scrolling across a row inside the current
        // block never runs a view callback.
        let start = self.index(offset).saturating_sub(4) / 8 * 8;
        let end = self.index(offset + room).saturating_add(12) / 8 * 8;
        // The VM clamps this range to the current row count. Keeping
        // the spare space here lets newly appended rows appear without
        // requiring a resize or a scroll first.
        start..end
    }
}

#[derive(Clone, Copy)]
struct Pick {
    from: (i64, i64),
    last: (i64, i64),
    modifiers: Modifiers,
    right: bool,
    twice: bool,
}

impl Pick {
    fn send(self, target: &str, phase: &str, w: &mut Window, cx: &mut Cx<Window>) {
        let (row, col) = self.last;
        let value = json!({"phase":phase,"row":row,"column":col,"from_row":self.from.0,"from_column":self.from.1,
            "shift":self.modifiers.shift,"ctrl":self.modifiers.control,"right":self.right,"twice":self.twice});
        w.invoke(target, "pick", vec![value], cx);
    }
}

#[derive(Clone, Default)]
pub(crate) struct Selection {
    drag: Rc<Cell<Option<Pick>>>,
    cursor: Rc<Cell<Option<(usize, usize)>>>,
    focused: Rc<Cell<bool>>,
}

impl Selection {
    pub(crate) fn dragging(&self) -> bool {
        self.drag.get().is_some()
    }
    pub(crate) fn release(&self) {
        self.drag.set(None);
    }

    fn cursor(&self, row: i64, column: i64) {
        if let (Ok(r), Ok(c)) = (usize::try_from(row), usize::try_from(column)) {
            self.cursor.set(Some((r, c)));
        }
    }
}

struct Grid {
    key: String,
    rows: Axis,
    cols: Axis,
    handle: ScrollHandle,
    selection: Selection,
    side: f32,
}

impl Grid {
    fn keyboard(self: &Rc<Self>, root: Element, cx: &mut Cx<Window>) -> Element {
        let focus = self.selection.focused.clone();
        let grid = self.clone();
        root.tab_stop()
            .focusable()
            .on_focus_changed(move |active, cx| {
                focus.set(*active);
                cx.invalidate_owner();
            })
            .on_key_down(cx.listener(move |w: &mut Window, e: &KeyDownEvent, cx| {
                let key = &e.keystroke;
                if !grid.selection.focused.get() || key.composing || key.modifiers.platform || key.modifiers.alt {
                    return;
                }
                let (last_row, last_col) = (grid.rows.count.saturating_sub(1), grid.cols.count.saturating_sub(1));
                let (r, c) = grid.selection.cursor.get().unwrap_or_default();
                let (r, c) = (r.min(last_row), c.min(last_col));
                let (y, x) = match key.key.as_str() {
                    "left" => (r, c.saturating_sub(1)),
                    "right" => (r, (c + 1).min(last_col)),
                    "down" => ((r + 1).min(last_row), c),
                    "up" => (r.saturating_sub(1), c),
                    "home" => (if key.modifiers.control { 0 } else { r }, 0),
                    "end" => (if key.modifiers.control { last_row } else { r }, last_col),
                    "space" | "enter" => (r, c),
                    _ => return,
                };
                cx.stop_propagation();
                grid.selection.cursor.set(Some((y, x)));
                grid.handle.reveal(cx, px(grid.rows.at(y)), px(grid.rows.at(y + 1)));
                grid.handle.reveal_across(cx, px(grid.side + grid.cols.at(x)), px(grid.side + grid.cols.at(x + 1)));
                let last = (y as i64, x as i64);
                let from = if key.modifiers.shift { (r as i64, c as i64) } else { last };
                let pick = Pick { from, last, modifiers: key.modifiers, right: false, twice: key.key == "enter" };
                pick.send(&grid.key, "start", w, cx);
                pick.send(&grid.key, "end", w, cx);
                cx.invalidate();
            }))
    }

    fn visible(&self, room: olo_kit::Size<Pixels>, w: &mut Window, cx: &mut Cx<Window>) {
        let at = self.handle.offset();
        let yr = self.rows.visible(-f32::from(at.y), f32::from(room.height));
        let xr = self.cols.visible(-f32::from(at.x), f32::from(room.width));
        w.visible(&self.key, yr, xr, cx);
    }

    fn cell(&self, point: Point<Pixels>) -> (i64, i64) {
        let offset = self.handle.offset();
        let origin = self.handle.bounds().origin;
        let x = f32::from(point.x - origin.x - offset.x) - self.side;
        let y = f32::from(point.y - origin.y - offset.y);
        let col = if x < 0.0 { -1 } else { self.cols.index(x).min(self.cols.count.saturating_sub(1)) as i64 };
        let row = if point.y < origin.y { -1 } else { self.rows.index(y).min(self.rows.count.saturating_sub(1)) as i64 };
        (row, col)
    }

    fn picks(self: &Rc<Self>, area: Element, cx: &mut Cx<Window>) -> Element {
        let (start, moving, end) = (self.clone(), self.clone(), self.clone());
        area.on_any_mouse_down(cx.listener(move |w: &mut Window, e: &MouseDownEvent, cx| {
            let from = start.cell(e.position);
            let pick = Pick { from, last: from, modifiers: e.modifiers, right: e.button == MouseButton::Right, twice: e.click_count == 2 };
            start.selection.drag.set(Some(pick));
            start.selection.cursor(from.0, from.1);
            pick.send(&start.key, "start", w, cx);
        }))
        .on_drag_move(cx.listener(move |w: &mut Window, e: &MouseMoveEvent, cx| {
            if let Some(mut pick) = moving.selection.drag.get() {
                let cell = moving.cell(e.position);
                if pick.last != cell {
                    pick.last = cell;
                    moving.selection.drag.set(Some(pick));
                    moving.selection.cursor(cell.0, cell.1);
                    pick.send(&moving.key, "move", w, cx);
                }
            }
        }))
        .on_window_mouse_up(cx.listener(move |w: &mut Window, e: &MouseUpEvent, cx| {
            if let Some(mut pick) = end.selection.drag.take() {
                pick.last = end.cell(e.position);
                end.selection.cursor(pick.last.0, pick.last.1);
                pick.send(&end.key, "end", w, cx);
            }
        }))
    }
}

pub(crate) fn height(n: &Node) -> f32 {
    n.number(if n.kind == "Table" { "row_height" } else { "height" }).unwrap_or(metrics::CONTROL_HEIGHT).max(1.0)
}

pub(crate) fn reveal(n: &Node, handle: &ScrollHandle, row: Option<usize>, column: Option<usize>, cx: &mut Cx<Window>) {
    if let Some(i) = row {
        let rows = Axis::new(n, if n.kind == "Table" { "rows" } else { "count" }, "heights", height(n));
        handle.reveal(cx, px(rows.at(i)), px(rows.at(i.saturating_add(1))));
    }
    if let Some(i) = column {
        let columns = Axis::new(n, "columns", "widths", n.number("column_width").unwrap_or(90.0));
        let side = n.number("side_width").unwrap_or_default();
        handle.reveal_across(cx, px(side + columns.at(i)), px(side + columns.at(i.saturating_add(1))));
    }
}

fn inset(cell: &Node, width: f32) -> Pixels {
    if cell.children.iter().any(|n| n.props.keys().any(|key| key == "pad" || key.starts_with("pad_"))) {
        return px(0.);
    }
    px(metrics::CELL_INSET.min(width * 0.5))
}

pub(crate) fn list(n: &Node, handle: &ScrollHandle, selection: &Selection, cx: &mut Cx<Window>, render: impl Fn(&Node, &mut Cx<Window>) -> Element) -> Element {
    let table = n.kind == "Table";
    let grid = Rc::new(Grid {
        key: n.key.clone(),
        rows: Axis::new(n, if table { "rows" } else { "count" }, "heights", height(n)),
        cols: Axis::new(n, "columns", "widths", n.number("column_width").unwrap_or(90.0)),
        handle: handle.clone(),
        selection: selection.clone(),
        side: n.number("side_width").unwrap_or_default(),
    });
    let mut content = div().relative().flex_shrink_0().h(px(grid.rows.extent()));
    let picking = table && n.callbacks.contains_key("pick");
    let cells = picking && grid.rows.count > 0 && grid.cols.count > 0;
    let selected = selection.cursor.get();
    content = if table { content.w(px(grid.cols.extent() + grid.side)) } else { content.w_full() };
    let mut headings = div().relative().size_full();
    let mut header = false;
    for child in &n.children {
        if child.props.contains_key("row") {
            let index = child.usize("row");
            let h = grid.rows.width(index);
            let mut line = div().id(child.key.clone()).absolute().top(px(grid.rows.at(index))).left(px(0.0)).right(px(0.0)).h(px(h)).flex().items_center().overflow_hidden();
            if table {
                line = line.agent("Row", format!("Row {}", index + 1));
            }
            for cell in &child.children {
                let element = render(cell, cx);
                if table {
                    let (x, w, cell_role, active) = if cell.props.contains_key("column") {
                        let i = cell.usize("column");
                        (grid.cols.at(i) + grid.side, grid.cols.width(i), "Cell", selected.unwrap_or_default() == (index, i))
                    } else {
                        (0.0, grid.side, "RowHeader", false)
                    };
                    let mut cell = div()
                        .absolute()
                        .left(px(x))
                        .w(px(w))
                        .px(inset(cell, w))
                        .h(px(h))
                        .overflow_hidden()
                        .agent(cell_role, title(cell))
                        .agent_clickable(cells)
                        .agent_selected(cells.then_some(selected.is_some() && active))
                        .child(element.size_full());
                    if cells && active && selection.focused.get() {
                        cell = cell.child(div().absolute().inset_0().border(px(1.)).border_color(style::c(theme::palette().keyboard_navigation)));
                    }
                    line = line.child(cell);
                } else {
                    line = line.child(element.flex_1());
                }
            }
            content = content.child(line);
        } else {
            header = true;
            let column = child.usize("column");
            let x = handle.offset().x + px(grid.cols.at(column) + grid.side);
            let width = grid.cols.width(column);
            headings =
                headings.child(render(child, cx).absolute().left(x).w(px(width)).px(inset(child, width)).h_full().overflow_hidden().agent("ColumnHeader", title(child)).agent_clickable(picking));
        }
    }
    if cells {
        content = grid.picks(content, cx);
    }
    let scrolled = grid.clone();
    let horizontal = handle.offset().x;
    let heading_height = if header { n.number("heading_height").unwrap_or(metrics::CONTROL_HEIGHT) } else { 0.0 };
    let scroller = ScrollView::new(handle)
        .horizontal(table)
        .margin(heading_height, 0.)
        .background(theme::palette().list_background)
        .on_scroll(cx.listener(move |w: &mut Window, at: &Point<Pixels>, cx| {
            if header && horizontal != at.x {
                cx.invalidate();
            }
            scrolled.visible(scrolled.handle.bounds().size, w, cx);
        }))
        .child(content);
    let laid_out = grid.clone();
    let mut result = div().relative().flex().flex_col().min_h_0().child(div().flex_1().min_h_0().child(scroller).on_bounds_changed(cx.listener(move |w: &mut Window, b: &Bounds<Pixels>, cx| {
        laid_out.visible(b.size, w, cx);
    })));
    if cells {
        result = grid.keyboard(result, cx);
    }
    if header {
        // Use the same inset and heading colours as a native column
        // list. Only the rows scroll vertically inside the well.
        let scale = cx.scale_factor();
        let frame = style::line_pixels(scale) * 2.0 / scale;
        let base = canvas(|g, b| {
            let colors = theme::palette().column_heading();
            style::vgradient(g, b, style::c(colors.gradient.0), style::c(colors.gradient.1));
            style::hline_above(g, b.left(), b.right(), b.bottom(), style::c(colors.rule));
            olo_kit::review::scroll_area(g, b);
        });
        let header = div().absolute().top(px(frame)).left(px(frame)).right(px(frame + SCROLL_BAR)).h(px(heading_height)).overflow_hidden().child(base.absolute().inset_0()).child(headings);
        result = result.child(if picking { grid.picks(header, cx) } else { header });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variable_prefix_keeps_visible_rows_and_picks_aligned() {
        let mut n = Node::default();
        n.props.insert("rows".into(), json!(1_000_000));
        n.props.insert("heights".into(), json!([24, 19, 32]));
        let rows = Axis::new(&n, "rows", "heights", 20.);
        assert_eq!(rows.ends.len(), 3);
        for i in [0, 1, 2, 3, 20, 500_000] {
            let start = rows.at(i);
            assert_eq!(rows.index(start), i);
            assert_eq!(rows.index(start + rows.width(i) / 2.), i);
            let range = rows.visible(start, 310.);
            assert!(range.contains(&i) && range.len() <= 40);
            assert_eq!(range, rows.visible(start + 1., 310.));
        }
        let empty = Axis::new(&Node::default(), "count", "heights", 20.);
        assert!(empty.visible(0., 310.).contains(&12));
    }
}
