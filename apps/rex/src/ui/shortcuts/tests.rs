use super::*;
use olo_kit::lint::drawn;
use olo_rex_client::KeymapBinding;

#[test]
fn configuration_requires_a_local_source_and_a_known_path() {
    use crate::hub::client::Call;
    let Some(desk) = crate::ui::client_tests::Desk::open("ui::shortcuts::tests::configuration_requires_a_local_source_and_a_known_path") else { return };
    let missing = drawn(&desk.window, |cx| cx.update_main_view(|v: &mut RexWindow, cx| v.run_command("client.config.copy_path", None, cx)).unwrap());
    assert!(matches!(missing, ProviderRun::Ready(Err(e)) if e.code == "refused" && e.message == "No configuration path is available"));

    let (control, mut requests) = desk.hub.rt.block_on(desk.hub.test_requests());
    let source = {
        let mut state = desk.hub.state.lock().unwrap();
        let mut host = crate::hub::HostRuntime::test_connected("work", HashMap::new());
        host.control = Some(control);
        state.host_order = vec!["local".into(), "work".into()];
        state.hosts.insert("work".into(), host);
        let mut policy = state.settings.policy_for_host("work", false);
        policy.allow_ui_remote_control = true;
        policy.allow_remote_control = true;
        state.settings.host_policies.insert("work".into(), policy);
        Source::capture(&state, "work").unwrap()
    };
    drawn(&desk.window, |cx| {
        cx.update_main_view(|v: &mut RexWindow, cx| v.message(WinMsg::SelectHost("work".into()), cx)).unwrap();
    });
    drawn(&desk.window, move |cx| {
        cx.update_main_view(move |v: &mut RexWindow, cx| {
            assert_eq!(v.active_host, "work");
            let destination = v.current_destination().unwrap();
            for id in ["client.config.reload", "app.reload_config", "client.config.copy_path"] {
                let command = keymap::decode_action(id, None).unwrap();
                let call = Call::queued(source.clone(), Instant::now() + Duration::from_secs(5));
                let result = v.remote_provider(&destination, &call, &command, "remote", false, cx);
                assert!(matches!(result, ProviderRun::Ready(Err(e)) if e.code == "refused" && e.message == "Only the local Rex server can manage this configuration."));
            }
        })
        .unwrap();
    });
    assert!(requests.try_recv().is_err());
}

#[test]
fn a_configuration_reload_cannot_report_success_after_reconnection() {
    let Some(desk) = crate::ui::client_tests::Desk::open("ui::shortcuts::tests::a_configuration_reload_cannot_report_success_after_reconnection") else { return };
    let (first, mut requests) = desk.hub.rt.block_on(desk.hub.test_requests());
    let (replacement, mut next) = desk.hub.rt.block_on(desk.hub.test_requests());
    desk.hub.state.lock().unwrap().hosts.get_mut("local").unwrap().control = Some(first);
    let result = drawn(&desk.window, |cx| cx.update_main_view(|v: &mut RexWindow, cx| v.run_command("app.reload_config", None, cx)).unwrap());
    desk.hub.rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (outcome, ()) = tokio::join!(result.finish(), async {
                let (request, reply) = requests.recv().await.unwrap();
                assert_eq!(request["method"], "server.config_reload");
                desk.hub.state.lock().unwrap().hosts.get_mut("local").unwrap().control = Some(replacement);
                reply.send(json!({"generation":9,"diagnostics":[]})).unwrap();
            });
            let error = outcome.unwrap_err();
            assert_eq!(error.message, "The local Rex server changed during the reload.");
            assert!(next.try_recv().is_err());
        })
        .await
        .unwrap();
    });
}

#[test]
fn removing_a_default_in_rex_keeps_the_menu_item_and_restore_returns_its_key() {
    let Some(desk) = crate::ui::client_tests::Desk::open("ui::shortcuts::tests::removing_a_default_in_rex_keeps_the_menu_item_and_restore_returns_its_key") else { return };
    let profile = crate::test_dir::new("rex-defaults-");
    let _client = crate::HostedRex::prepare(profile.path()).unwrap();
    desk.install_sidebar_menu();
    olo_kit_base::keys::use_command_profile("olo.rex");
    olo_kit_base::keys::set(&olo_protocol::KeyboardProfile::builtin(olo_protocol::Platform::Windows));
    let (ctrl, mut requests) = desk.hub.rt.block_on(desk.hub.test_requests_at(Some(31)));
    for removed in [false, true, false] {
        let (reply, desktop) = desk.hub.rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                let (result, ()) = tokio::join!(keymap::negotiate(&ctrl, "local", &[], &[]), async {
                    let (request, respond) = requests.recv().await.unwrap();
                    assert_eq!(request["method"], "client.keymap");
                    let layer = &request["payload"]["defaults"][0];
                    assert_eq!(layer["name"], "olo-desktop");
                    let mut bindings: Vec<KeymapBinding> = serde_json::from_value(layer["bindings"].clone()).unwrap();
                    assert!(bindings.iter().any(|b| b.action == "client.sidebar.toggle" && b.keys == ["ctrl+shift+b"]));
                    if removed {
                        bindings.retain(|b| b.action != "client.sidebar.toggle");
                    }
                    for binding in &mut bindings {
                        binding.source = Some("olo-desktop".into());
                    }
                    respond.send(json!({"bindings":bindings, "config":{"path":"init.lua","exists":true}})).unwrap();
                });
                result.unwrap()
            })
            .await
            .unwrap()
        });
        let mut engine = KeymapEngine::new(&reply.bindings, &[], &[]);
        engine.use_desktop(&desktop);
        app().keymap = engine;
        let owner = drawn(&desk.window, |cx| {
            cx.update_main_view(|v: &mut RexWindow, cx| {
                let mut menus = v.build_menu_bar();
                olo_kit::menu::resolve(&mut menus, true);
                assert!(menus.iter().flat_map(|m| &m.items).any(|item| matches!(item, olo_kit::MenuItem::Action(a) if a.enabled && a.command.as_ref() == "app.toggle_sidebar")));
                olo_kit::menu::menus_beginning(cx, menus);
                olo_kit::menu::shortcut_command(cx, &olo_kit::Keystroke::parse("ctrl-shift-b").unwrap())
            })
            .unwrap()
        });
        assert_eq!(owner.as_deref(), (!removed).then_some("app.toggle_sidebar"));
    }
}

#[test]
fn copy_shortcuts_reach_the_cursor_but_leave_literal_queries_alone() {
    let Some(desk) = crate::ui::client_tests::Desk::open("ui::shortcuts::tests::copy_shortcuts_reach_the_cursor_but_leave_literal_queries_alone") else { return };
    let profile = crate::test_dir::new("rex-copy-order-");
    let _client = crate::HostedRex::prepare(profile.path()).unwrap();
    let block = Arc::new(Mutex::new(crate::hub::BlockRuntime::new(40, 12, &TerminalTheme::default())));
    let session = serde_json::from_value(json!({
        "session_id":"s", "revision":1, "active_window_id":"w",
        "windows":[{"window_id":"w", "focused_block_id":"b", "layers":[{
            "kind":"tiled", "layer_id":"tile", "blocks":[{"block_id":"b"}]
        }]}]
    }))
    .unwrap();
    {
        let mut state = desk.hub.state.lock().unwrap();
        state.blocks.insert(BlockKey { host_key: "local".into(), session_id: "s".into(), block_id: "b".into() }, block.clone());
        let host = state.hosts.get_mut("local").unwrap();
        host.session_summaries.push(olo_rex_client::SessionSummary { session_id: "s".into(), label: "Work".into() });
        host.sessions.insert("s".into(), session);
    }
    drawn(&desk.window, |cx| {
        cx.update_main_view(|v: &mut RexWindow, cx| {
            v.message(WinMsg::SelectSession("local".into(), "s".into()), cx);
        })
        .unwrap()
    });
    let enter = || {
        let run = drawn(&desk.window, |cx| cx.update_main_view(|v: &mut RexWindow, cx| v.run_command("pane.copy_mode.enter", None, cx)).unwrap());
        assert!(matches!(run, ProviderRun::Ready(Ok(_))));
        drawn(&desk.window, |_| ());
        assert!(block.lock().unwrap().copy_mode.is_some());
    };
    let key = |key: &'static str| {
        drawn(&desk.window, move |cx| cx.headless_key(key)).recv_timeout(Duration::from_secs(5)).unwrap();
        drawn(&desk.window, |_| ());
    };
    let binding = |chord: &str| KeymapBinding { keys: vec![chord.into()], action: "pane.copy_mode.exit".into(), ..Default::default() };
    app().keymap.rebuild(&[binding("ctrl+b>x"), binding("v")], &[], &[]);
    enter();
    key("ctrl-b");
    assert!(app().keymap.pending());
    key("x->x");
    assert!(block.lock().unwrap().copy_mode.is_none());
    enter();
    key("/->/");
    key("v->v");
    assert_eq!(block.lock().unwrap().copy_mode.as_ref().unwrap().search_prompt.as_ref().unwrap().1, "v");
    key("escape");
    key("f->f");
    key("v->v");
    assert!(block.lock().unwrap().copy_mode.is_some());
    key("v->v");
    assert!(block.lock().unwrap().copy_mode.is_none());
}

#[test]
fn hosted_command_shift_searches_backwards_then_enters_copy_mode() {
    let Some(desk) = crate::ui::client_tests::Desk::open("ui::shortcuts::tests::hosted_command_shift_searches_backwards_then_enters_copy_mode") else { return };
    let profile = crate::test_dir::new("rex-shift-");
    let _client = crate::HostedRex::prepare(profile.path()).unwrap();
    olo_kit_base::keys::set(&olo_protocol::KeyboardProfile::builtin(olo_protocol::Platform::Mac));
    let (control, _replies) = desk.hub.rt.block_on(desk.hub.test_requests());
    let target = crate::hub::files::install_test_pane(&desk.hub, control);
    let block = {
        let mut state = desk.hub.state.lock().unwrap();
        state.host_order = vec!["local".into(), target.host_key.clone()];
        let host = state.hosts.get_mut(&target.host_key).unwrap();
        host.session_summaries.push(olo_rex_client::SessionSummary { session_id: target.session_id.clone(), label: "Keys".into() });
        state.blocks[&target].clone()
    };
    drawn(&desk.window, move |cx| {
        cx.update_main_view(|v: &mut RexWindow, cx| v.message(WinMsg::SelectSession(target.host_key, target.session_id), cx)).unwrap();
    });
    drawn(&desk.window, |cx| {
        cx.update_main_view(|v: &mut RexWindow, cx| v.local_action("terminal.find", cx)).unwrap();
    });
    assert!(drawn(&desk.window, |cx| cx.update_main_view(|v: &mut RexWindow, cx| v.find_field.as_ref().unwrap().is_focused(cx)).unwrap()));
    let first = {
        let mut b = block.lock().unwrap();
        b.terminal.vt_write(b"needle one\r\nneedle two\r\nneedle three");
        b.search.set_needle(Some("needle")).unwrap();
        b.search.run().unwrap();
        assert_eq!(b.search.total_matches(), 3);
        assert!(b.search.select_next().unwrap());
        let first = b.search.selected_index().unwrap();
        assert!(b.search.select_next().unwrap());
        assert_ne!(b.search.selected_index(), Some(first));
        first
    };
    let binding = |keys: &str, action: &str| KeymapBinding { keys: vec![keys.into()], action: action.into(), ..Default::default() };
    app().keymap.rebuild(&[binding("shift+cmd+g", "client.find.previous"), binding("shift+cmd+c", "pane.copy_mode.enter")], &[], &[]);
    let command = |keys: &'static str| {
        drawn(&desk.window, move |cx| cx.headless_command_key(keys)).recv_timeout(Duration::from_secs(5)).unwrap();
        drawn(&desk.window, |_| ());
    };
    command("ctrl-shift-g");
    assert_eq!(block.lock().unwrap().search.selected_index(), Some(first));
    drawn(&desk.window, |cx| cx.update_main_view(|v: &mut RexWindow, cx| v.message(WinMsg::FindClose, cx)).unwrap());
    command("ctrl-c");
    assert!(block.lock().unwrap().copy_mode.is_none());
    command("ctrl-shift-c");
    assert!(block.lock().unwrap().copy_mode.is_some());
    drawn(&desk.window, |cx| cx.headless_key("l->l")).recv_timeout(Duration::from_secs(5)).unwrap();
    drawn(&desk.window, |_| ());
    assert!(block.lock().unwrap().copy_mode.is_some());
    drawn(&desk.window, |cx| cx.headless_key("escape")).recv_timeout(Duration::from_secs(5)).unwrap();
    drawn(&desk.window, |_| ());
    assert!(block.lock().unwrap().copy_mode.is_none());
}

#[test]
fn a_forwarded_key_releases_once_on_focus_loss_before_key_up() {
    let Some(desk) = crate::ui::client_tests::Desk::open("ui::shortcuts::tests::a_forwarded_key_releases_once_on_focus_loss_before_key_up") else { return };
    let profile = crate::test_dir::new("rex-key-release-");
    let _client = crate::HostedRex::prepare(profile.path()).unwrap();
    let (control, mut requests) = desk.hub.rt.block_on(desk.hub.test_requests_at(Some(75)));
    // The focused pane already belongs to the client sending this key.
    let owner = control.client_id().expect("The test client needs an ID.");
    let session = serde_json::from_value(json!({
        "session_id":"s", "revision":1, "active_window_id":"w",
        "windows":[{"window_id":"w", "focused_block_id":"b", "layers":[{
            "kind":"tiled", "layer_id":"tile", "blocks":[{"block_id":"b","owner":owner}]
        }]}]
    }))
    .unwrap();
    {
        let mut state = desk.hub.state.lock().unwrap();
        let block = crate::hub::BlockRuntime::new(40, 12, &TerminalTheme::default());
        state.blocks.insert(BlockKey { host_key: "local".into(), session_id: "s".into(), block_id: "b".into() }, Arc::new(Mutex::new(block)));
        let host = state.hosts.get_mut("local").unwrap();
        host.session_summaries.push(olo_rex_client::SessionSummary { session_id: "s".into(), label: "Keys".into() });
        host.sessions.insert("s".into(), session);
    }
    drawn(&desk.window, |cx| {
        cx.update_main_view(|v: &mut RexWindow, cx| v.message(WinMsg::SelectSession("local".into(), "s".into()), cx)).unwrap();
    });
    desk.hub.test_action_queue(&control);
    let binding = KeymapBinding { keys: vec!["ctrl+b".into(), "v".into()], action: "client.key.forward".into(), ..Default::default() };
    app().keymap.rebuild(&[binding], &[], &[]);
    drawn(&desk.window, |cx| {
        cx.update_main_view(|v: &mut RexWindow, cx| {
            let first = KeyDownEvent { keystroke: olo_kit::Keystroke::parse("ctrl-b").unwrap(), is_held: false };
            assert!(v.configured_key(&first, false, cx));
            v.release_configured_key(&olo_kit::KeyUpEvent { keystroke: first.keystroke }, cx);
            assert!(app().keymap.pending());
            let mut last = KeyDownEvent { keystroke: olo_kit::Keystroke::parse("v->v").unwrap(), is_held: false };
            assert!(v.configured_key(&last, false, cx));
            last.is_held = true;
            assert!(v.configured_key(&last, false, cx));
            v.window_activated(false, cx);
            assert!(v.configured_key(&last, false, cx));
        })
        .unwrap();
    });

    // The mock peer must see the release even if the original key-up was
    // lost to a different window. Drain the queue again after a late key-up.
    let barrier = || {
        let source = Source::capture(&desk.hub.state.lock().unwrap(), "local").unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        assert!(desk.hub.queue_client_action(&source, async move {
            let _ = tx.send(());
        }));
        rx
    };
    let released = barrier();
    desk.hub.rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            for (phase, text) in [("press", "v"), ("repeat", "v"), ("release", "")] {
                // The window can finish sizing the terminal before or
                // between these keys. Acknowledge that pane's resize.
                let (request, reply) = loop {
                    let (request, reply) = requests.recv().await.unwrap();
                    if request["method"] != "com.superlogical.terminal.resize" {
                        break (request, reply);
                    }
                    assert_eq!(request["payload"]["session_id"], "s");
                    assert_eq!(request["payload"]["block_id"], "b");
                    let _ = reply.send(json!({}));
                };
                assert_eq!(request["method"], "client.key");
                let payload = &request["payload"];
                assert_eq!(payload["session_id"], "s");
                assert_eq!(payload["block_id"], "b");
                assert_eq!(payload["prefix"], json!(["ctrl+b"]));
                assert_eq!(payload["key"]["key"], "key_v");
                assert_eq!(payload["key"]["action"], phase);
                assert_eq!(payload["key"]["text"], text);
                reply.send(json!({"handled":phase != "release"})).unwrap();
            }
            released.await.unwrap();
        })
        .await
        .unwrap();
    });
    drawn(&desk.window, |cx| {
        cx.update_main_view(|v: &mut RexWindow, cx| {
            v.release_configured_key(&olo_kit::KeyUpEvent { keystroke: olo_kit::Keystroke::parse("v").unwrap() }, cx);
        })
        .unwrap();
    });
    desk.hub.rt.block_on(async { tokio::time::timeout(Duration::from_secs(5), barrier()).await.unwrap().unwrap() });
    assert!(requests.try_recv().is_err());
}
