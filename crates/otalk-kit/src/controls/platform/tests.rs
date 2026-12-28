use super::*;
fn node(kind: &str, children: Vec<Node>) -> Node {
    Node { kind: kind.into(), children, ..Default::default() }
}
fn view(nodes: Vec<Node>) -> View {
    View { nodes, ..Default::default() }
}

#[test]
fn only_the_first_frame_of_a_new_screenshot_window_requests_a_picture() {
    for (host, id, snapshot, restarted, asks) in [
        (Foundation::Capture, 1, false, false, true),
        (Foundation::Capture, 1, true, false, false),
        (Foundation::Capture, 1, false, true, false),
        (Foundation::Capture, 2, true, true, false),
        (Foundation::Capture, 2, false, true, true),
        (Foundation::None, 1, false, false, false),
    ] {
        let mut platform = Platform::default();
        platform.opening(host, id, snapshot, restarted);
        assert_eq!(platform.take_capture_request(), asks);
        assert!(!platform.take_capture_request());
    }
}

#[test]
fn the_host_must_match_and_no_parent_can_capture_an_action() {
    let folder = || node("FolderView", vec![]);
    let panel = || node("Panel", vec![folder()]);
    assert!(slot(&view(vec![panel()]), Foundation::Files).is_some());
    assert!(slot(&view(vec![panel()]), Foundation::None).is_none());
    assert!(slot(&view(vec![panel()]), Foundation::Activity).is_none());
    for kind in ["press", "context", "drag"] {
        let mut owner = panel();
        owner.callbacks.insert(kind.into(), 1);
        assert!(slot(&view(vec![owner]), Foundation::Files).is_none());
    }
    let mut hidden = panel();
    hidden.props.insert("away".into(), Value::Bool(true));
    assert!(slot(&view(vec![hidden]), Foundation::Files).is_none());
    let terminal = || node("TerminalLayout", vec![]);
    assert!(slot(&view(vec![terminal()]), Foundation::Rex).is_some());
    assert!(slot(&view(vec![terminal()]), Foundation::None).is_none());
    assert!(slot(&view(vec![terminal(), terminal()]), Foundation::Rex).is_none());
    assert!(slot(&view(vec![node("Button", vec![terminal()])]), Foundation::Rex).is_none());
    let screen = || node("CapturePreview", vec![]);
    let actions = || node("CaptureActions", vec![]);
    assert!(slot(&view(vec![screen(), actions(), actions()]), Foundation::Capture).is_none());
    assert!(slot(&view(vec![screen(), actions()]), Foundation::Capture).is_some());
    assert!(slot(&view(vec![node("VolumePicker", vec![]), node("UsageMap", vec![])]), Foundation::Storage).is_none());
}
