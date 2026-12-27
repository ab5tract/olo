use super::*;

const VISITS: &str = r#"app Visits {
    state picked = 0
    view {
        Panel {
            ItemList(id: "visits", name: "Visits", height: 126) {
                ListItem(name: "First visit", selected: picked == 0, press: () => picked = 0) {
                    Text("Union Bay", name: "Site")
                    Text("Sample", style: .caption)
                    Text("2026", name: "Date", digits: true)
                }
                ListItem(name: "With note", selected: picked == 1, press: () => picked = 1) {
                    Column(grow: 1) {
                        Text("Mallard", emphasis: true, name: "Species")
                        Text("By the reeds", style: .caption, name: "Note")
                    }
                    Text("4", digits: true, name: "Count")
                }
                ListItem(name: "No note", selected: picked == 2, press: () => picked = 2) {
                    Column(grow: 1) { Text("Robin", emphasis: true) }
                    Text("21", digits: true)
                }
                ListItem(name: "Last visit", selected: picked == 3, press: () => picked = 3) {
                    Column(grow: 1) {
                        Text("Osprey", emphasis: true)
                        Text("Above the pier", style: .caption)
                    }
                    Text("3", digits: true)
                }
            }
        }
        Commands("Navigate") {
            Button("First", id: "first", press: () => picked = 0)
            Button("Last", id: "last", press: () => picked = 3)
        }
    }
}"#;

#[test]
fn list_selection_reaches_the_well_and_keeps_text_inset() {
    let _lint = Lint::new();
    let hub = open_source(VISITS);
    let w = &hub.windows[&1];
    for scale in SCALES {
        for width in [330, 720] {
            press(w, "otalk:first");
            wait(w);
            let nodes = room(w, width, 320, scale);
            let [well, first, pair, single] = ["Visits", "First visit", "With note", "No note"].map(|name| named(&nodes, name));
            let frame = scroll_frame(scale);
            let check = |row: &UiNode| {
                near(row.x, well.x + frame, "highlight begins at the inner edge");
                near(right(row), right(well) - frame - SCROLL_BAR, "highlight ends before the bar");
            };
            assert_eq!(first.selected, Some(true));
            check(first);
            check(pair);
            near(first.y, well.y + frame, "first highlight");
            near(first.height, 30., "inline date");
            near(pair.height, 48., "captioned row");
            near(single.height, 30., "row without a note");
            near(bottom(first), pair.y, "first two rows meet");
            near(bottom(pair), single.y, "next two rows meet");
            for (row, start, end) in [(first, "Site", "Date"), (pair, "Species", "Count")] {
                near(named(&nodes, start).x - row.x, m::CELL_INSET, "left inset");
                near(right(row) - right(named(&nodes, end)), m::CELL_INSET, "right inset");
            }
            let lines = lint::drawn(w, review::drawn_lines);
            let y = |label| baseline(&lines, label);
            near(y("Mallard"), y("4"), "count on the first baseline");
            near(y("By the reeds") - y("Mallard"), 18., "caption pitch");
            near(y("Robin") - y("By the reeds"), 30., "next name");
            near(y("Robin"), y("21"), "single-line count");
            let ink = lint::drawn(w, review::drawn_text);
            for label in ["2026", "4", "21"] {
                let text = ink.iter().find(|t| t.label == label).unwrap_or_else(|| panic!("Missing {label} at {scale}×, width {width}: {ink:?}"));
                near(right(first) - text.rect.right(), m::CELL_INSET, "painted right edge");
            }

            press(w, "otalk:last");
            wait(w);
            let nodes = lint::nodes(w);
            let last = named(&nodes, "Last visit");
            check(last);
            assert_eq!(last.selected, Some(true));
            near(last.height, 48., "last row fully visible");
            near(bottom(last), bottom(well) - frame, "last highlight");
        }
    }
    w.close();
}

#[test]
fn plain_list_headings_follow_the_first_and_last_text_edges() {
    let _lint = Lint::new();
    check_headings("", "");
    check_headings("", r#"ListItem { Text("Stops") }"#);
}

#[test]
fn list_headings_honor_the_apps_horizontal_padding() {
    let _lint = Lint::new();
    check_headings("(pad_left:20, pad_right:30)", "");
}

fn check_headings(padding: &str, before: &str) {
    let app = r#"app Stops {
            state picked = 0
            view {
                Panel {
                    ListItemPADDING { Text("Site", name:"Site heading", style:.heading); Text("Count", name:"Count heading", style:.heading) }
                    ItemList(name:"Stops") {
                        BEFORE
                        ListItem(press:()=>picked=1, name:"Pier stop") { Text("Pier", name:"Location"); Text("4", name:"Reading", digits:true) }
                    }
                }
            }
        }"#;
    let hub = open_source(&app.replace("PADDING", padding).replace("BEFORE", before));
    let w = &hub.windows[&1];
    for scale in SCALES {
        for width in [330, 720] {
            let nodes = room(w, width, 320, scale);
            let start = named(&nodes, "Site heading").x;
            let end = right(named(&nodes, "Count heading"));
            let ink = lint::drawn(w, review::drawn_text);
            let title = ink.iter().find(|t| t.label == "Count").unwrap();
            let gap = (end - title.rect.right()) * scale;
            assert!((-0.02..=1.02).contains(&gap), "{gap} pixels after Count at {scale}×");
            if padding.is_empty() {
                near(end, right(named(&nodes, "Reading")), "value heading");
                near(start, named(&nodes, "Location").x, "name heading");
            } else {
                let well = named(&nodes, "Stops");
                near(start - well.x, 20., "explicit start");
                near(right(well) - end, 30., "explicit end");
            }
        }
    }
    w.close();
}

#[test]
fn disabling_a_list_keeps_the_selected_row_and_its_baselines() {
    let _lint = Lint::new();
    let source = VISITS.replace("picked = 0\n", "picked = 1\n").replace("ItemList(id:", "ItemList(disabled: true, id:");
    check_disabled_visits(&source);
    check_disabled_visits(&source.replace("height: 126) {", r#"height: 190) { Form { Text("Filter") }"#));
}

fn check_disabled_visits(source: &str) {
    let hub = open_source(source);
    let w = &hub.windows[&1];
    for scale in SCALES {
        let nodes = room(w, 720, 320, scale);
        let pair = named(&nodes, "With note");
        let lines = lint::drawn(w, review::drawn_lines);
        near(baseline(&lines, "Mallard"), baseline(&lines, "4"), "disabled count on the title line");
        near(baseline(&lines, "By the reeds") - baseline(&lines, "Mallard"), 18., "disabled caption pitch");
        near(pair.height, 48., "disabled captioned row");
        assert_eq!(pair.role.as_str(), "ListItem");
        assert_eq!(pair.selected, Some(true));
        assert!(!pair.enabled && !pair.clickable);
    }
    w.close();
}

#[test]
fn compact_and_large_list_rows_leave_passive_controls_in_place() {
    let _lint = Lint::new();
    let hub = open_source(
        r#"app Stops {
            state picked = 0
            view {
                Panel {
                    ItemList(height: 22, name: "One line") {
                        ListItem(name: "Small row", press: () => picked = 1) { Text("Stop"); Text("7", digits: true) }
                    }
                    ItemList(height: 170, name: "Routes") {
                        ListItem(name: "Large row", press: () => picked = 2) {
                            Column(grow: 1) { Text("Pier", size: 20); Text("North", style: .caption) }
                            Text("34", digits: true)
                        }
                        ListItem(name: "Passive") { Text("Service"); Text("62", digits: true) }
                        ListItem(name: "Fixed", height: 36, press: () => picked = 3) { Text("Office") }
                    }
                }
            }
        }"#,
    );
    let w = &hub.windows[&1];
    for scale in SCALES {
        let nodes = room(w, 390, 410, scale);
        let [list, small, routes, large, passive, fixed] = ["One line", "Small row", "Routes", "Large row", "Passive", "Fixed"].map(|name| named(&nodes, name));
        near(small.height, list.height - 2. * scroll_frame(scale), "short well uses the available hit area");
        let ink = lint::drawn(w, review::drawn_text);
        near(ink.iter().find(|t| t.label == "Stop").unwrap().middle, list.y + list.height * 0.5, "short label centred");
        assert!(large.height >= style::line_row(20.) + style::line_row(style::PLAIN_SIZE) + 2. * m::TIGHT - 1.);
        let lines = lint::drawn(w, review::drawn_lines);
        near(baseline(&lines, "Pier"), baseline(&lines, "34"), "larger name and count");
        near(passive.x - routes.x, m::TEXT_INSET, "passive gutter");
        near(passive.height, m::CONTROL_HEIGHT, "passive height");
        near(fixed.y - bottom(passive), m::SPACING, "explicit row spacing");
        near(fixed.height, 36., "explicit height");
    }
    w.close();
}

#[test]
fn the_largest_text_on_either_side_sets_the_first_baseline() {
    let _lint = Lint::new();
    let app = r#"app Totals {
        state picked = 0
        view {
            Panel {
                ItemList(name: "Totals") {
                    ListItem(name: "Large name", press: () => picked = 1) {
                        Text("Bay", name: "Large title", size: FONT)
                        Text("2", digits: true)
                    }
                    ListItem(name: "Large number", press: () => picked = 2) {
                        Column(grow: 1) { Text("Pier"); Text("North", style: .caption) }
                        Text("34", name: "Large count", digits: true, size: FONT)
                    }
                    ListItem(name: "Large middle", press: () => picked = 3) {
                        Text("Lake")
                        Text("East", name: "Large label", size: FONT)
                        Text("8", digits: true)
                    }
                }
            }
        }
    }"#;
    for size in [20., 96.] {
        let hub = open_source(&app.replace("FONT", &format!("{size}")));
        let w = &hub.windows[&1];
        for scale in SCALES {
            let nodes = room(w, 720, 690, scale);
            let lines = lint::drawn(w, review::drawn_lines);
            for (name, other, large) in [("Bay", "2", "Large title"), ("Pier", "34", "Large count"), ("Lake", "East", "Large label"), ("Lake", "8", "Large label")] {
                near(baseline(&lines, name), baseline(&lines, other), "first baseline");
                near(named(&nodes, large).height, style::line_row(size), "full height for the largest face");
            }
        }
        w.close();
    }
}

#[test]
fn explicit_column_and_list_spacing_take_precedence_over_automatic_rows() {
    let _lint = Lint::new();
    let hub = open_source(
        r#"app Stops {
            state picked = 0
            view {
                Panel {
                    ItemList(name: "Custom", height: 190) {
                        ListItem(name: "Spaced", press: () => picked = 1) {
                            Column(grow: 1, gap: 10) {
                                Text("Pier", name: "Place")
                                Text("North", style: .caption, name: "Side")
                            }
                        }
                        ListItem(name: "Aligned", press: () => picked = 2) {
                            Column(grow: 1, align: .start, justify: .end) {
                                Text("Bridge")
                                Text("South", style: .caption)
                            }
                        }
                        ListItem(name: "Fixed label", press: () => picked = 3) { Text("Harbor", shrink: 0) }
                    }
                    ItemList(name: "Compact", density: .compact, height: 80) {
                        ListItem(name: "First stop", press: () => picked = 4) { Text("Market") }
                        ListItem(name: "Last stop", press: () => picked = 5) { Text("Stadium") }
                    }
                }
            }
        }"#,
    );
    let w = &hub.windows[&1];
    for scale in SCALES {
        let nodes = room(w, 520, 440, scale);
        near(named(&nodes, "Side").y - bottom(named(&nodes, "Place")), 10., "explicit column gap");
        let well = named(&nodes, "Custom");
        for row in ["Spaced", "Aligned", "Fixed label"] {
            near(named(&nodes, row).x - well.x, m::TEXT_INSET, "custom row gutter");
        }
        near(named(&nodes, "Last stop").y - bottom(named(&nodes, "First stop")), m::TIGHT, "compact list spacing");
    }
    w.close();
}
