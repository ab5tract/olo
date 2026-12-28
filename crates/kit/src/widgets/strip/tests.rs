use super::*;

#[test]
fn tab_icons_track_the_painted_title_at_each_vertical_offset() {
    use olo_interface::{Cx, ParentElement as _, View, div};
    struct Strips;
    impl View for Strips {
        type Message = ();
        fn body(&mut self, _: &mut Cx<Self>) -> Element {
            let icon = |name: String| -> PaintFn { Rc::new(move |g, b| g.agent(agent::Node::label(name.clone(), b))) };
            let mut rows = div().flex().flex_col();
            for i in 0..4 {
                let tab = |name: &str| StripTab { label: format!("{name} {i}").into(), icon: Some(icon(format!("{name} mark {i}"))), ..Default::default() };
                let strip = TabStrip::new(format!("strip-{i}"), vec![tab("Project"), tab("Shell")], 1).extra_icons(0, vec![icon(format!("Second mark {i}"))], 0);
                rows = rows.child(div().w_full().h(px(STRIP_HEIGHT)).child(strip)).child(div().h(px(1.)));
            }
            rows
        }
    }
    let _lint = crate::lint::Lint::new();
    let w = crate::open_window(crate::WindowOptions::new("Strips", 640., 210.), |_| Strips);
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        crate::lint::drawn(&w, move |cx| cx.set_headless_scale(scale));
        crate::lint::until_drawn(&w, "tab strip scale", move |_, cx| cx.scale_factor() == scale);
        let text = crate::lint::drawn(&w, crate::review::drawn_text);
        let nodes = crate::lint::nodes(&w);
        for i in 0..4 {
            for (label, mark) in [("Project", "Project"), ("Project", "Second"), ("Shell", "Shell")] {
                let title = text.iter().find(|t| t.label == format!("{label} {i}")).unwrap();
                let name = format!("{mark} mark {i}");
                let icon = nodes.iter().find(|n| n.name.as_deref() == Some(name.as_str())).unwrap();
                let distance = (icon.y + icon.height / 2. - title.middle).abs() * scale;
                assert!(distance <= 0.501, "{scale}× {name} is {distance} pixels off center");
            }
        }
    }
    w.close();
}

#[test]
fn a_side_strip_reviews_its_rows_separately_from_the_sidebar() {
    use olo_interface::{Cx, ParentElement as _, View, div};
    use olo_kit_base::layout_review::{Parts, Pos2, Rect, review};

    struct Side;
    impl View for Side {
        type Message = ();
        fn body(&mut self, _: &mut Cx<Self>) -> Element {
            let strip = TabStrip::new("tabs", vec![StripTab { label: "Studio".into(), ..Default::default() }], 0).side();
            div().flex().size_full().child(div().w(px(80.)).flex_shrink_0()).child(div().flex_1().child(strip))
        }
    }

    let _lint = crate::lint::Lint::new();
    let window = crate::open_window(crate::WindowOptions::new("Tabs", 320., 160.), |_| Side);
    let parts = crate::lint::drawn(&window, crate::review::drawn_parts);
    let nodes = crate::lint::nodes(&window);
    window.close();
    let title = crate::words::tr("New Tab");
    let label = parts.texts.iter().find(|t| t.label == title).unwrap();
    let button = nodes.iter().find(|n| n.role == "Button" && n.name.as_deref() == Some(title)).unwrap();
    assert!(button.x < label.rect.left() && (button.x + button.width - label.rect.right()).abs() <= 1.);
    // Place the same count two points low beside New Tab, first in
    // the sidebar and then in the strip's own icon column.
    let near = |left| {
        let mut count = label.clone();
        count.label = "6".into();
        count.left = left;
        count.baseline += 2.;
        count.middle += 2.;
        count.rect = Rect::from_min_size(Pos2 { x: left, y: label.rect.top() + 2. }, 8., label.rect.height());
        let sample = Parts { texts: vec![count, label.clone()], grids: parts.grids.clone(), ..Default::default() };
        review(&sample, 320., 160., 1.).iter().any(|f| f.kind == "near-level")
    };
    assert!(!near(52.));
    assert!(near(label.left - 20.));
}

#[test]
fn filling_tabs_shares_free_space_without_moving_the_close_or_new_tab_offscreen() {
    let fit = |room, fill| tab_widths(&[100., 140., 180.], room, 80., fill, f32::INFINITY);
    assert_eq!(fit(545., false), [100., 140., 180.]);
    assert_eq!(fit(545., true), [142., 182., 220.]);
    assert_eq!(fit(219., true), fit(219., false));
    assert_eq!(tab_widths(&[100., 140.], 320., 80., true, 160.), [160., 160.]);
    assert!(tab_widths(&[], 320., 80., true, 160.).is_empty());
}

#[test]
fn tab_icons_reserve_the_title_and_count_every_omission() {
    assert_eq!(fit_icons(20. + 3. * ICON_STEP, 3, 0, 18.), (3, 0));
    assert_eq!(fit_icons(38. + 2. * ICON_STEP, 3, 1, 18.), (2, 2));
    assert_eq!(fit_icons(38. + ICON_STEP, 3, 0, 18.), (1, 2));
    assert_eq!(fit_icons(20., 3, 4, 18.), (0, 7));
    assert_eq!(fit_icons(0., 0, 5, 18.), (0, 5));
}

#[test]
fn tabs_take_what_their_titles_need_and_the_widest_give_way() {
    // Room for all: each as it needs.
    assert_eq!(fit_widths(&[200.0, 140.0, 140.0], 600.0, 140.0), vec![200.0, 140.0, 140.0]);
    // Up to the grid, so a title isn't a fraction too wide for its tab.
    assert_eq!(fit_widths(&[238.06, 158.18], 600.0, 140.0), vec![240.0, 160.0]);
    // Not: the widest cut back, the others as they were.
    assert_eq!(fit_widths(&[300.0, 140.0, 140.0], 500.0, 140.0), vec![220.0, 140.0, 140.0]);
    assert_eq!(fit_widths(&[300.0, 260.0, 140.0], 600.0, 140.0), vec![230.0, 230.0, 140.0]);
    // They fit, but not each rounded up to the grid: the widest down.
    assert_eq!(fit_widths(&[226.388, 201.164, 189.008, 199.796], 818.0, 120.0), vec![226.0, 202.0, 190.0, 200.0]);
    // One under the cap keeps what its name needs, up to the grid.
    assert_eq!(fit_widths(&[37.3, 120.0, 120.0], 250.0, 40.0), vec![38.0, 106.0, 106.0]);
    // Not even at the narrowest: all alike.
    assert_eq!(fit_widths(&[300.0, 140.0, 140.0], 300.0, 140.0), vec![100.0, 100.0, 100.0]);
}

#[test]
fn a_tab_dropped_among_a_groups_joins_it() {
    let g = [None, Some(0), Some(0), None];
    // Tab 3 put between tabs 1 and 2: in group 0.
    assert_eq!(dropped_into(&g, 3, 2, true), Some(0));
    // Tab 1 dragged past the group's end, over the tab after: out.
    assert_eq!(dropped_into(&g, 1, 3, false), None);
}

/// The chosen tab of a group, tinted: in every terminal's colours and
/// every group colour, light and dark, it stands off the terminal's
/// ground and its title reads; a tab in no group, or the option off,
/// keeps the terminal's colours.
#[test]
fn a_tinted_chosen_tab_stands_out_and_reads() {
    let theme = theme::palette().theme.clone();
    for mode in [olo_theme::ThemeMode::Light, olo_theme::ThemeMode::Dark] {
        let groups: Vec<StripGroup> = olo_theme::looks::palette(&theme, mode).group_colors().iter().map(|g| StripGroup { name: g.name.into(), color: style::c(g.fill) }).collect();
        for term in olo_theme::looks::terminals(&theme, mode) {
            let (ground, text) = (style::c(term.background), style::c(term.foreground));
            for g in 0..groups.len() {
                let tabs = vec![StripTab { group: Some(g), ..Default::default() }, StripTab::default()];
                let strip = TabStrip::new("t", tabs, 0).groups(groups.clone()).content(ground, text);
                let plain = strip.chosen_folder(Folder::of(strip.content), 0);
                assert_eq!((plain.front, plain.front_ink), (ground, text), "off: the terminal's colours");
                let strip = strip.tint_chosen(true);
                let c = strip.chosen_folder(Folder::of(strip.content), 0);
                assert!(contrast(c.front, ground) >= TINT_OFF, "{} {}: the tab is hardly off the ground ({:.2})", term.id, groups[g].name, contrast(c.front, ground));
                assert!(contrast(c.front_ink, c.front) >= 4.5, "{} {}: its title doesn't read ({:.2})", term.id, groups[g].name, contrast(c.front_ink, c.front));
                assert_eq!(strip.chosen_folder(Folder::of(strip.content), 1).front, ground, "no group: the terminal's colours");
            }
        }
    }
}

#[test]
fn a_custom_grey_tab_has_readable_ink() {
    let grey = |v| style::c([v, v, v, 255]);
    let tabs = vec![StripTab { group: Some(0), ..Default::default() }];
    let strip = TabStrip::new("t", tabs, 0).groups(vec![StripGroup { name: "Garden".into(), color: grey(171) }]).content(grey(96), grey(226)).tint_chosen(true);
    let tab = strip.chosen_folder(Folder::of(strip.content), 0);
    assert!(contrast(tab.front_ink, tab.front) >= 4.5);
}

#[test]
fn a_group_goes_between_groups() {
    let g = [Some(0), Some(0), Some(1), Some(1), None];
    assert_eq!(group_place(&g, 1, 1), 0);
    assert_eq!(group_place(&g, 0, 2), 2);
}
