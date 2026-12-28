//! Observe Olo's terminal fallback without claiming the Mac client's
//! replacement arguments, which its public shortcut list omits.
use super::*;

#[test]
fn the_focused_pane_receives_word_keys_or_structured_keys_as_requested() {
    let Some(desk) = Desk::open_otalk("key_input::the_focused_pane_receives_word_keys_or_structured_keys_as_requested") else { return };
    olo_kit_base::keys::set(&olo_protocol::KeyboardProfile::builtin(olo_protocol::Platform::Mac));
    let block = select_copy_test_pane(&desk);
    let owner = {
        let mut b = block.lock().unwrap();
        b.data_connected = true;
        b.input_ready = true;
        b.frame.owner
    };
    drawn(&desk.window, |cx| cx.headless_active(true));
    olo_kit::lint::until_drawn(&desk.window, "a focused terminal", |view: &mut RexWindow, cx| view.focus.is_focused(cx) && view.terminal_focus.is_some());
    let key = drawn(&desk.window, |cx| cx.update_main_view(|v: &mut RexWindow, _| v.focused_block_key().unwrap()).unwrap());
    assert!(Arc::ptr_eq(&block, &desk.hub.state.lock().unwrap().blocks[&key]));
    let mut writes = desk.hub.test_terminal_writes(&key.host_key);
    let event = |name, mods| {
        json!({
            "key":name, "mods":mods, "action":"press", "text":"", "consumed_mods":"", "composing":false, "unshifted_codepoint":0
        })
    };
    for (sequence, flags) in [(b"".as_slice(), 0), (b"\x1b[>1u".as_slice(), 1), (b"\x1b[<u".as_slice(), 0)] {
        block.lock().unwrap().terminal.vt_write(sequence);
        for (chord, name, plain) in [
            ("ctrl-backspace", "backspace", None),
            ("ctrl-left", "arrow_left", None),
            ("ctrl-right", "arrow_right", None),
            ("alt-left", "arrow_left", Some("\x1bb")),
            ("alt-right", "arrow_right", Some("\x1bf")),
        ] {
            let (focused, current, connection) = drawn(&desk.window, |cx| {
                cx.update_main_view(|v: &mut RexWindow, cx| {
                    assert!(v.focus.is_focused(cx) && v.window_active && v.terminals_shown.get());
                    let target = v.terminal_focus.as_ref().unwrap();
                    (target.key.clone(), target.owner, target.control.clone())
                })
                .unwrap()
            });
            assert!(connection.same_connection(&desk.ctrl));
            assert_eq!(focused, key);
            assert_eq!(current, owner);
            {
                let b = block.lock().unwrap();
                assert_eq!(b.frame.owner, owner);
                assert!(b.copy_mode.is_none());
                assert_eq!(b.terminal.kitty_keyboard_flags(), flags);
            }
            assert!(app().keymap.active_mode_name().is_none());
            assert!(!app().keymap.pending());
            let expected = if let Some(text) = plain {
                desk.key(chord);
                if flags == 0 { json!(text) } else { event(name, "alt") }
            } else {
                drawn(&desk.window, move |cx| cx.headless_command_key(chord)).recv_timeout(WAIT).unwrap();
                drawn(&desk.window, |_| ());
                event(name, "ctrl")
            };
            assert_eq!(writes(), [json!([key.session_id, key.block_id, expected])], "{chord} with flags {flags}");
        }
    }
}
