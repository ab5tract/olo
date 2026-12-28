//! When a list fits only one line, put the current group beside its item.

use super::*;
use olo_kit::widgets::SCROLL_BAR;

fn plain(n: &Node) -> bool {
    automatic(n)
        && !n.props.keys().any(|k| k.starts_with("pad") || k.starts_with("margin") || k.ends_with("width") || k.ends_with("height") || matches!(k.as_str(), "gap" | "justify" | "align" | "border"))
}

fn text(n: &Node) -> bool {
    n.kind == "Text" && n.usize("lines") <= 1 && !n.flag("wrap") && n.callbacks.is_empty() && !gestures::enabled(n) && plain(n)
}

impl Controls {
    pub(super) fn grouped_list(&self, n: &Node, room: f32, mut flow: Flow<'_>, selected: bool, gestures: &gestures::Gestures, cx: &mut Cx<Window>) -> Option<ScrollView> {
        if !n.callbacks.is_empty() || !children(n).next().is_some_and(lists::heading) {
            return None;
        }
        let mut font = style::PLAIN_SIZE;
        let mut label = 0_f32;
        let mut empty = false;
        let mut rows = 0;
        let mut starts = Vec::new();
        for node in children(n) {
            if lists::heading(node) {
                if empty || !text(node) {
                    return None;
                }
                font = font.max(font_size(node));
                let heading = natural(node) + 1.;
                label = label.max(heading);
                starts.push((rows, heading));
                empty = true;
            } else {
                if node.kind != "ListItem" || !plain(node) || node.flag("lead") || !node.string("subject").is_empty() || gestures::enabled(node) || !(1..=2).contains(&children(node).count()) {
                    return None;
                }
                for cell in children(node) {
                    if !text(cell) {
                        return None;
                    }
                    font = font.max(font_size(cell));
                }
                rows += 1;
                empty = false;
            }
        }
        let line = style::line_row(font);
        let row = line + 2. * m::TIGHT;
        if empty || rows == 0 || room < line || room >= 2. * row {
            return None;
        }
        let scale = cx.scale_factor();
        let width = flow.width - SCROLL_BAR - 4. * style::line_pixels(scale) / scale;
        let label = label.min(0.4 * width);
        // Move both columns together. The heading stays outside the
        // hit area and the trailing value keeps its usual inset.
        let space = width - m::SPACING - 2. * m::CELL_INSET - lists::ROW_INSET;
        if space - label < m::TIGHT {
            return None;
        }
        // Share one label width until it would cut an item. Then
        // reclaim only the spare space under that group's heading.
        if starts.iter().any(|&(_, own)| own < label) {
            let mut parts = children(n).peekable();
            for (_, own) in &mut starts {
                parts.next();
                let mut column = label;
                while let Some(item) = parts.next_if(|child| child.kind == "ListItem") {
                    if column <= *own {
                        continue;
                    }
                    let gap = if flow.shallow() {
                        m::TIGHT
                    } else if flow.short() {
                        m::STACK
                    } else {
                        flow.density.for_node(item).gap()
                    };
                    let mark = if flow.columns.is_some_and(|c| c.marks) { 14. + gap } else { 0. };
                    let needed = children(item).map(|cell| natural(cell) + 1. + gap).sum::<f32>() - gap + mark;
                    column = column.min((space - needed).max(*own));
                }
                *own = column;
            }
        }
        let pitch = (room.min(row) * scale).round() / scale;
        let extra = (room - pitch).max(0.);
        let above = (extra * scale / 2.).floor() / scale;
        let scroller = &self.scroll[&n.key];
        let handle = &scroller.handle;
        handle.wheel_row_pitch((pitch * scale).round() as i32);
        let navigation = scroller.navigation();
        let index = move |y: f32| ((y / pitch).round() as usize).min(rows - 1);
        let offset = -f32::from(handle.visual_offset().y);
        let visible = index(offset);
        // Align each heading with the first item in its group, or
        // with the item in view if the first has scrolled away.
        let active = starts.partition_point(|&(first, _)| first <= visible) - 1;
        starts[active].0 = visible;
        let mut titles = starts.into_iter();
        let focused = navigation.is_some_and(|nav| nav.focused(cx));
        // The heading still occupies a row in the old layout. Carry
        // the selection across that change, even in a read-only list.
        // Afterward, let the user scroll away from the selection.
        let stacked = handle.bounds_for_item(0).is_some_and(|b| b.size.height > px(0.));
        let keep = if navigation.is_some() || stacked { scroller.item_to_keep(cx) } else { None };
        let scroll = ScrollView::new(handle).focused(focused).background(theme::palette().list_background).margin(above, extra - above);
        let scroll = scroll.on_scroll(move |offset, cx| {
            if index(-f32::from(offset.y)) != visible {
                cx.invalidate_owner();
            }
        });
        flow.line_height = Some(pitch);
        flow.item_font = Some(font);
        flow.grouped = true;
        let rtl = matches!(olo_kit::words::current().code, "ar" | "fa" | "he" | "ur");
        let mut inset = 0.;
        let mut position = 0;
        let items = children(n).enumerate().map(|(i, node)| {
            if lists::heading(node) {
                // Leave the heading before its items in reading order.
                // Its own scroll slot keeps the keyboard indices stable.
                let (at, own) = titles.next().unwrap();
                let label = own.min(label);
                flow.width = space - label;
                inset = m::CELL_INSET + label + m::SPACING;
                let top = (at - position) as f32 * pitch;
                let text = self.element(node, false, selected, gestures, Flow { width: label, right: rtl, ..flow }, cx);
                let mut title = div().absolute().top(px(top)).w(px(label)).h(px(pitch)).child(text);
                title = if rtl { title.right(px(m::CELL_INSET)) } else { title.left(px(lists::ROW_INSET)) };
                if let Some(nav) = navigation {
                    title = nav.row(title, &n.key, i, node, gestures, cx);
                }
                return div().relative().h(px(0.)).flex_shrink_0().child(title);
            }
            // Compacting the list or filtering out a heading can
            // move an item by a whole row without changing its index.
            if keep == Some(i) && (offset - position as f32 * pitch).abs() > 0.51 / scale {
                handle.scroll_to_item(cx, i);
            }
            position += 1;
            let child = self.element(node, false, selected, gestures, flow, cx);
            let mut item = div().relative().flex().min_w_0().h(px(pitch)).pl(px(lists::ROW_INSET)).pr(px(m::CELL_INSET)).child(child.w_full());
            if let Some(nav) = navigation {
                item = nav.row(item.id(node.key.clone()), &n.key, i, node, gestures, cx);
            }
            let row = div().flex().min_w_0().h(px(pitch)).flex_shrink_0();
            let row = if rtl { row.pr(px(inset)) } else { row.pl(px(inset)) };
            row.child(stretch(item, 1.))
        });
        Some(scroll.children(items))
    }
}
