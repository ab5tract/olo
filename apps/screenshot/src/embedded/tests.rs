use super::*;

#[test]
fn a_record_command_belongs_to_the_native_menu_only() {
    let blank = Allowed { idle: true, capture: true, ..Allowed::default() };
    assert!(blank.allows("capture-new"));
    assert!(!blank.allows("capture-save"));
    assert!(!blank.allows("capture-copy"));
    let loaded = Allowed { copy: true, save: true, ..blank };
    assert!(loaded.allows("capture-copy") && loaded.allows("capture-save"));
    for cmd in ["screen", "window", "region", "pause", "stop", "encoder-cpu", "camera", "--record", "capture-record"] {
        assert!(!loaded.allows(cmd));
    }
    for cmd in ["capture-new", "capture-copy", "capture-save", "record"] {
        assert!(!Allowed::default().allows(cmd));
    }
}

#[test]
fn recording_choices_follow_the_available_encoders() {
    let mut options = RecordOptions::default();
    assert!(options.toggle("gif"));
    let menu = options.record_menu(None);
    for cmd in ["sound-microphone", "sound-computer", "encoder-vaapi", "encoder-nvidia", "codec-hevc", "codec-av1"] {
        assert!(!menu.find_action(cmd).unwrap().enabled, "{cmd}");
    }
    for cmd in ["window", "screen", "region", "library", "encoder-cpu", "codec-h264", "countdown-10"] {
        assert!(menu.find_action(cmd).unwrap().enabled, "{cmd}");
    }
    assert!(options.toggle("countdown-10"));
    assert_eq!(options.recordings.countdown, 10);
    assert!(options.toggle("show-clicks"));
    assert!(options.recordings.show_clicks);
    assert!(!options.toggle("unknown"));
}

#[test]
fn every_preview_size_is_in_device_pixels() {
    let room = (157., 90.);
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        let (width, height) = fitted(room, scale, (1920, 1080)).unwrap();
        let border = 4. * style::line_pixels(scale);
        assert!(width as f32 + border <= room.0 * scale);
        assert!(height as f32 + border <= room.1 * scale);
        assert!((width as f32 * 9. / 16. - height as f32).abs() <= 1.);
        assert_eq!(fitted(room, scale, (10, 5)), Some((10, 5)));
    }
    assert_eq!(fitted((0., 0.), 1., (100, 100)), None);
}

#[test]
fn a_pending_form_holds_the_capture_buttons_and_menu() {
    let _lint = olo_kit::lint::Lint::new();
    let w = olo_kit::open_window(olo_kit::WindowOptions::new("Preview", 360., 210.), |_| CaptureSession::empty());
    olo_kit::lint::drawn(&w, |cx| {
        cx.update_main_view(|s: &mut CaptureSession, cx| {
            s.busy = false;
            s.configure(false, false, false, 0, "First", 0, cx);
            assert!(s.allowed().capture);
            s.pending_form(true, cx);
            assert!(!s.allowed().idle && !s.allowed().capture);
            assert!(!s.otalk_menus()[0].find_action("capture-new").unwrap().enabled);
            s.configure(true, true, false, 5, "Next", 1, cx);
            assert!(!s.allowed().capture);
            s.pending_form(false, cx);
            assert!(s.allowed().capture);
            assert_eq!(s.settings.delay, 5);
            assert_eq!(s.name, "Next");
        })
        .unwrap();
    });
    w.close();
}
