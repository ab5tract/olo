//! An app's windows as see-through as Preferences ▸ Windows ▸ App Rules
//! says: on the screen and in a workspace's picture, but not filling a
//! display, nor in a picture of one window alone.
use super::touch_input_tests::Window;
use crate::{
    render::{output_elements, window_picture, workspace_picture},
    shell::WindowElement,
    test_panels::{Rig, WIDTH, isolated},
};
use olo_protocol::{Request, Settings};
use smithay::{
    backend::renderer::{Color32F, element::Element, pixman::PixmanRenderer},
    utils::{Physical, Point},
    wayland::shell::xdg::XdgShellHandler,
};

/// Windows 0 and 1, each on a display of its own, the last one active.
fn two(rig: &mut Rig) -> ([Window; 2], [WindowElement; 2]) {
    let apps = [Window::framed(rig, 0), Window::framed(rig, 1)];
    let windows = [0, 1].map(|n| rig.state.all_windows().into_iter().find(|w| w.app_id() == format!("olo.test.touch-{n}")).unwrap());
    rig.request_ok(Request::Activate { id: windows[1].id() });
    (apps, windows)
}

/// `app`'s opacity changed as Preferences does.
fn set(rig: &mut Rig, app: &str, opacity: Option<(u8, u8)>) {
    let mut settings: Settings = rig.state.settings.clone();
    settings.tiling.set_app_opacity(app, opacity);
    rig.state.set_settings(settings);
}

/// The opacity of what is in front at `at`.
fn at<E: Element>(elements: &[E], at: Point<i32, Physical>) -> f32 {
    elements.iter().find(|e| e.geometry(1.0.into()).contains(at)).expect("nothing is drawn there").alpha()
}

/// The opacity `w` is drawn with on its display: what its app draws, and
/// its tab, which must have the same.
fn drawn(rig: &Rig, w: &WindowElement) -> f32 {
    let space = &rig.state.space;
    let output = rig.state.display_of(w).unwrap();
    let corner = space.element_location(w).unwrap() - space.output_geometry(&output).unwrap().loc;
    let mut renderer = PixmanRenderer::new().unwrap();
    let (elements, _) = output_elements(&output, space, [], &mut renderer, None, Color32F::BLACK, false);
    let [content, tab] = [(150, 120), (12, 8)].map(|(x, y)| at(&elements, (corner.x + x, corner.y + y).into()));
    assert!(w.decorated());
    assert_eq!(content, tab, "the window and its tab differ");
    content
}

#[test]
fn an_apps_windows_are_as_opaque_as_chosen() {
    isolated("input_handler::opacity_tests::an_apps_windows_are_as_opaque_as_chosen", || {
        let mut rig = Rig::start();
        let (_apps, [amber, blue]) = two(&mut rig);
        assert_eq!((drawn(&rig, &amber), drawn(&rig, &blue)), (1.0, 1.0));

        // One app's, at once; not another's.
        set(&mut rig, "olo.test.touch-0", Some((90, 60)));
        assert_eq!((drawn(&rig, &amber), drawn(&rig, &blue)), (0.6, 1.0));
        set(&mut rig, "olo.test.touch-1", Some((80, 50)));
        assert_eq!((drawn(&rig, &amber), drawn(&rig, &blue)), (0.6, 0.8));
        rig.request_ok(Request::Activate { id: amber.id() });
        assert_eq!((drawn(&rig, &amber), drawn(&rig, &blue)), (0.9, 0.5));

        // Never less than can be seen, whatever the settings say.
        set(&mut rig, "olo.test.touch-0", Some((0, 0)));
        assert_eq!(drawn(&rig, &amber), 0.2);
        set(&mut rig, "olo.test.touch-0", None);
        assert_eq!((drawn(&rig, &amber), drawn(&rig, &blue)), (1.0, 0.5));
    });
}

#[test]
fn a_window_that_says_its_app_later_goes_by_its_rule() {
    isolated("input_handler::opacity_tests::a_window_that_says_its_app_later_goes_by_its_rule", || {
        let mut rig = Rig::start();
        let (mut apps, [amber, _]) = two(&mut rig);
        set(&mut rig, "org.example.Editor", Some((100, 70)));
        assert_eq!(drawn(&rig, &amber), 1.0);
        apps[0].app_id(&mut rig, "org.example.Editor");
        assert_eq!(drawn(&rig, &amber), 0.7);
    });
}

#[test]
fn a_full_screen_window_and_a_picture_of_one_are_opaque() {
    isolated("input_handler::opacity_tests::a_full_screen_window_and_a_picture_of_one_are_opaque", || {
        let mut rig = Rig::start();
        let (mut apps, [amber, blue]) = two(&mut rig);
        for n in [0, 1] {
            set(&mut rig, &format!("olo.test.touch-{n}"), Some((40, 40)));
        }
        let output = rig.panels[0].clone();
        let mut renderer = PixmanRenderer::new().unwrap();
        for w in [&amber, &blue] {
            assert_eq!(drawn(&rig, w), 0.4);
            let (alone, size, _) = window_picture(&mut renderer, &rig.state.space, &[], &output, w.id()).unwrap();
            assert!(!alone.is_empty() && size.w > 0);
            assert!(alone.iter().all(|e| e.alpha() == 1.0), "a picture of one window is see-through");
        }
        // (A picture of the workspace is what the workspace looks like.)
        let there = [(amber.clone(), rig.state.space.element_location(&amber).unwrap())];
        let (whole, _) = workspace_picture(&mut renderer, &output, &rig.state.space, &there);
        assert_eq!(at(&whole, (150, 120).into()), 0.4);

        rig.state.fullscreen_request(blue.0.toplevel().unwrap().clone(), None);
        apps[1].follow_sizes(&mut rig);
        assert!(blue.meta().fullscreen.get());
        assert_eq!(blue.opacity(), 1.0);
        // (With another in front of it, on the same display.)
        rig.state.space.map_element(amber.clone(), (WIDTH, 0), false);
        rig.request_ok(Request::Activate { id: amber.id() });
        rig.state.space.refresh();
        let (elements, _) = output_elements(&rig.panels[1], &rig.state.space, [], &mut renderer, None, Color32F::BLACK, false);
        let there: Vec<f32> = elements.iter().filter(|e| e.geometry(1.0.into()).contains(Point::from((150, 120)))).map(|e| e.alpha()).collect();
        assert_eq!(there, [0.4, 1.0], "see-through in front, and full screen behind it");
        rig.state.unfullscreen_request(blue.0.toplevel().unwrap().clone());
        assert_eq!(blue.opacity(), 0.4);
    });
}
