use super::*;
use std::time::Duration;

#[test]
fn marks_keep_their_shaped_offsets_when_a_cell_is_centered() {
    let mut anchor = CellAnchor::default();
    let at = |x, y| point(px(x), px(y));
    assert_eq!(anchor.place(0, at(12., 0.), || 29.), at(29., 0.));
    assert_eq!(anchor.place(0, at(18., 0.), || panic!("recentered the first mark")), at(35., 0.));
    assert_eq!(anchor.place(0, at(18., -4.5), || panic!("recentered the upper mark")), at(35., -4.5));
    assert_eq!(anchor.place(0, at(16., 3.), || panic!("recentered the lower mark")), at(33., 3.));
    assert_eq!(anchor.place(7, at(24., 0.), || 44.), at(44., 0.));
}

#[test]
fn ideographic_spaces_go_through_the_selected_fonts() {
    assert!(!wants_color_emoji("\u{3000}", true));
    assert!(!wants_color_emoji("\u{2003}", false));
    assert!(wants_color_emoji("😃", true));
}

#[test]
fn rounded_fills_keep_the_same_straight_edges_as_flat_cells() {
    for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
        for origin in [263., 73., -17., 0.] {
            let first = cell_start(origin, scale);
            let cell = (10. * scale).ceil() / scale;
            for offset in [0., 1., 3., 74., 77., 79.] {
                let start = (first + offset * cell) * scale;
                let flat = (origin + offset * cell) * scale;
                assert!((start - start.round()).abs() < 0.001);
                assert!(start.round() + 0.5 >= flat - 0.001 && start.round() - 0.5 < flat);
            }
        }
    }
    // At the color change in a five-cell selection on a 1.5× grid.
    assert_eq!(cell_start(263., 1.5) * 1.5 + 77. * 15., 1549.);
}

#[test]
fn isolated_edge_backgrounds_end_at_the_grid_boundary() {
    for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
        let cw = (7.0 * scale).ceil() / scale;
        for (col, span) in [(0, 1), (79, 1), (78, 2), (79, 2)] {
            let (x, width) = background_span(col, span, 80, cw);
            assert_eq!((x * scale).round(), col as f32 * (7.0 * scale).ceil());
            assert_eq!(((x + width) * scale).round(), (col + span).min(80) as f32 * (7.0 * scale).ceil());
        }
    }
}

#[test]
fn cursor_strokes_follow_device_pixels_and_default_to_the_existing_shape() {
    let native = CursorLook::default();
    assert_eq!(native.radius(8., 17.), px(0.));
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        let line = 1. / scale;
        assert_eq!(native.stroke(line, 2.), (2., 1.));
        for width in [0.5, 1., 1.5, 2., 2.5, 3.] {
            let look = CursorLook { thickness: Some(width), rounded: true, ..native };
            let (drawn, alpha) = look.stroke(line, 2.);
            assert!((drawn * alpha * scale - width).abs() < 0.001);
            assert!(look.radius(drawn, 17.) <= px(drawn * 0.5));
        }
    }
}

#[test]
fn a_held_resize_quiets_the_trail_then_typing_starts_it_again() {
    let mut term = GhosttyTerminal::new(47, 39).unwrap();
    let mut state = olo_rex_vt::RenderState::new().unwrap();
    let mut frame = crate::frame::Frame::new();
    term.vt_write(&[b'X'; 52]);
    frame.capture(&mut state, &term).unwrap();
    let cursor = |frame: &crate::frame::Frame, term: &GhosttyTerminal, smooth| cursor_motion_at(frame.header.as_ref().unwrap().1.viewport_pos, smooth, frame, term);
    let track = effects::Track::default();
    let owner = frame.owner;
    let choice = Some((settings::CursorEffect::Comet, Duration::from_millis(180)));
    let trail = |ms, at| track.step(Duration::from_millis(ms), owner, at, choice, None).is_some();
    assert_eq!(cursor(&frame, &term, true), Some((5, 1)));
    assert!(!trail(0, cursor(&frame, &term, true)));
    term.resize(57, 39, 10, 22).unwrap();
    assert_eq!(cursor(&frame, &term, false), Some((5, 1)));
    assert_eq!(cursor(&frame, &term, true), None);
    assert!(!trail(1, cursor(&frame, &term, true)));

    frame.capture(&mut state, &term).unwrap();
    assert_eq!(cursor(&frame, &term, true), Some((52, 0)));
    assert!(!trail(151, cursor(&frame, &term, true)));
    term.vt_write(b"Y");
    frame.capture(&mut state, &term).unwrap();
    assert!(trail(152, cursor(&frame, &term, true)));
    term.resize(57, 40, 10, 22).unwrap();
    assert_eq!(cursor(&frame, &term, true), None);
}

#[test]
fn blink_stops_at_blur_and_restarts_visible_at_focus_or_after_motion() {
    let visual = PaneVisualState::default();
    let style = PaneStyle::default();
    assert_eq!(style.blink_ms, None);
    assert_eq!(style.cursor_effect, None);
    assert!(!style.smooth_resize && !style.display_p3);
    let at = Duration::from_millis;
    let caret = Some(((3, 2), 500));
    assert_eq!(visual.blink_at(at(0), None), None);
    assert_eq!(visual.blink_at(at(30), caret), Some((true, 0.5)));
    assert_eq!(visual.blink_at(at(530), caret), Some((false, 0.5)));
    assert_eq!(visual.blink_at(at(625), None), None);
    assert_eq!(visual.blink_at(at(640), caret), Some((true, 0.5)));
    assert_eq!(visual.blink_at(at(1140), caret), Some((false, 0.5)));
    assert_eq!(visual.blink_at(at(1150), Some(((4, 2), 500))), Some((true, 0.5)));
}

#[test]
fn changing_the_blink_interval_starts_a_full_visible_period() {
    let visual = PaneVisualState::default();
    let at = Duration::from_millis;
    let bar = |ms| Some(((2, 5), ms));
    assert_eq!(visual.blink_at(at(0), bar(500)), Some((true, 0.5)));
    assert_eq!(visual.blink_at(at(720), bar(500)), Some((false, 0.28)));
    assert_eq!(visual.blink_at(at(750), bar(700)), Some((true, 0.7)));
    assert_eq!(visual.blink_at(at(1450), bar(700)), Some((false, 0.7)));
}

#[test]
fn rounding_only_changes_the_outer_ends_of_a_selection() {
    let selected = Some((2, 6));
    assert_eq!(selection_ends(selected, false, 2, 1), (false, false));
    assert_eq!(selection_ends(selected, true, 2, 1), (true, false));
    assert_eq!(selection_ends(selected, true, 3, 1), (false, false));
    assert_eq!(selection_ends(selected, true, 5, 2), (false, true));
    assert_eq!(selection_ends(Some((3, 3)), true, 2, 2), (true, true));
}

#[test]
fn both_selection_colors_come_from_the_original_cell() {
    let (ink, paper, accent) = (Rgb::new(1, 2, 3), Rgb::new(4, 5, 6), Rgb::new(7, 8, 9));
    assert_eq!(selected_colors(&PaneStyle::default(), ink, paper, None, accent), (ink, accent));
    let invert = PaneStyle { selection_fg: SelectionColor::CellBackground, selection_bg: SelectionColor::CellForeground, ..Default::default() };
    assert_eq!(selected_colors(&invert, ink, paper, Some(accent), accent), (paper, ink));
}

#[test]
fn pane_synthesis_respects_the_selected_emphasis() {
    assert_eq!(pane_raster(&PaneStyle::default(), true, true), olo_kit::FontRaster::default());
    let mut style = PaneStyle { synthesize: true, smoothing: false, ..Default::default() };
    let raster = pane_raster(&style, true, true);
    assert!(raster.no_smoothing && raster.synthesize_italic && raster.synthesize_bold);
    style.bold = false;
    style.smoothing = true;
    let raster = pane_raster(&style, true, true);
    assert!(!raster.no_smoothing && raster.synthesize_italic && !raster.synthesize_bold);
    assert_eq!(pane_raster(&style, false, false), olo_kit::FontRaster::default());
}

#[test]
fn the_terminal_fallback_stays_with_a_custom_family_across_emphasis() {
    let family = "Unavailable Studio Family";
    assert!(pane_font(&PaneStyle::default(), Some(family), false, false).fallbacks.is_none());
    let choices = PaneStyle { mono_fallback: true, ..Default::default() };
    for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
        let font = pane_font(&choices, Some(family), bold, italic);
        assert_eq!(font.family.as_str(), family);
        assert_eq!(font.fallbacks.unwrap().fallback_list(), olo_theme::fonts::MONO);
    }
}

#[test]
fn the_selected_face_can_disable_emphasis_and_ligatures() {
    let choices = PaneStyle { face: Some("Medium".into()), bold: false, italic: false, ..Default::default() };
    let font = pane_font(&choices, Some("Example Mono"), true, true);
    assert_eq!(font.weight, FontWeight::NORMAL);
    assert_eq!(font.style, FontStyle::Normal);
    assert_eq!(font.face_style.as_ref().map(AsRef::<str>::as_ref), Some("Medium"));
    assert_eq!(font.features.is_calt_enabled(), Some(false));
}
