//! Exercise Rex prompt events with real workspace input and the reply channel
//! of the in-memory control connection. No desktop service handles these calls.

use super::*;

fn many() -> Value {
    let rows = (0..30).map(|n| json!({"id":format!("k{n}"),"title":format!("Group {n}")})).collect::<Vec<_>>();
    json!({"kind":"pick","title":"Choose a group","items":rows})
}

fn visible(desk: &Desk) -> Vec<String> {
    drawn(&desk.window, |cx| {
        cx.agent_nodes().iter().filter(|node| node.role == "Row" && node.name.as_ref().is_some_and(|n| n.starts_with("Group "))).filter_map(|node| Some(node.value.as_ref()?.to_string())).collect()
    })
}

fn wheel(desk: &Desk) {
    let at = drawn(&desk.window, |cx| cx.agent_nodes().iter().find(|node| node.role == "Row" && node.name.as_ref().is_some_and(|n| n.starts_with("Group "))).unwrap().bounds.center());
    drawn(&desk.window, move |cx| cx.headless_wheel(at, olo_kit::point(px(0.), px(1600.)))).recv_timeout(WAIT).unwrap();
}

#[test]
fn the_wheel_reaches_the_last_choice_without_submitting_it() {
    let Some(mut desk) = Desk::open_sized("prompts::the_wheel_reaches_the_last_choice_without_submitting_it", 380., 234.) else { return };
    desk.grant(true);
    desk.prompt("wheel", many());
    assert!(!visible(&desk).iter().any(|id| id == "k29"));
    wheel(&desk);
    assert!(visible(&desk).iter().any(|id| id == "k29"));
    assert!(desk.replies.try_recv().is_err());
    desk.click("Group 29");
    assert_eq!(desk.reply("wheel")["result"], json!({"ids":["k29"]}));
}

#[test]
fn keyboard_pages_use_the_visible_rows_and_leave_free_text_alone() {
    let Some(mut desk) = Desk::open_sized("prompts::keyboard_pages_use_the_visible_rows_and_leave_free_text_alone", 380., 234.) else { return };
    desk.grant(true);
    desk.prompt("page", many());
    let rows = visible(&desk).len();
    assert!((1..10).contains(&rows));
    desk.key("pagedown");
    desk.key("enter");
    assert_eq!(desk.reply("page")["result"], json!({"ids":[format!("k{rows}")]}));
    let mut custom = many();
    custom["allow_other"] = true.into();
    custom["value"] = "Group".into();
    desk.prompt("custom", custom);
    wheel(&desk);
    desk.key("enter");
    assert_eq!(desk.reply("custom")["result"], json!({"text":"Group"}));
}

#[test]
fn filtered_multi_pick_remembers_hidden_choices_and_submits_ids_in_server_order() {
    let Some(mut desk) = Desk::open("prompts::filtered_multi_pick_remembers_hidden_choices_and_submits_ids_in_server_order") else { return };
    desk.grant(true);
    desk.prompt(
        "many",
        json!({"kind":"pick","title":"Choose teams","multiple":true,"items":[
            {"id":"second","title":"Alpha"},{"id":"extra","title":"Beta"},{"id":"first","title":"Zulu"}
        ]}),
    );
    desk.key("z->z");
    desk.key("ctrl-space");
    desk.key("backspace");
    desk.key("a->a");
    desk.click("Alpha");
    drawn(&desk.window, |cx| {
        let nodes = cx.agent_nodes();
        assert!(nodes.iter().any(|n| n.name.as_ref().is_some_and(|name| name.as_ref() == "Alpha") && n.checked == Some(true)));
        assert!(!nodes.iter().any(|n| n.name.as_ref().is_some_and(|name| name.as_ref() == "Zulu")));
        let count = olo_kit::tr!("{} selected", 2).to_string();
        assert!(nodes.iter().any(|n| n.name.as_ref().is_some_and(|name| name.as_ref() == count.as_str())));
    });
    desk.key("enter");
    assert_eq!(desk.reply("many")["result"], json!({"ids":["second","first"]}));
}

#[test]
fn no_match_cannot_select_a_hidden_row_and_deleting_the_filter_recovers() {
    let Some(mut desk) = Desk::open("prompts::no_match_cannot_select_a_hidden_row_and_deleting_the_filter_recovers") else { return };
    desk.grant(true);
    desk.prompt("empty", many());
    desk.key("z->z");
    desk.key("enter");
    assert!(visible(&desk).is_empty());
    assert!(desk.replies.try_recv().is_err());
    desk.key("backspace");
    desk.key("enter");
    assert_eq!(desk.reply("empty")["result"], json!({"ids":["k0"]}));
}

#[test]
fn a_busy_or_missing_destination_does_not_cancel_another_clients_prompt() {
    let Some(mut desk) = Desk::open("prompts::a_busy_or_missing_destination_does_not_cancel_another_clients_prompt") else { return };
    desk.grant(true);
    desk.prompt("input", json!({"kind":"input","title":"Name","placeholder":"Type a label","confirm":"Keep"}));
    desk.prompt("overlap", many());
    assert_eq!(desk.reply("overlap")["error"]["code"], "not_supported");
    desk.event("client_prompt_requested", json!({"call_id":"absent","session_id":"other","block_id":"missing","prompt":many(),"timeout_ms":30000}));
    assert_eq!(desk.reply("absent")["error"]["code"], "not_supported");
    desk.key("a->a");
    desk.key("b->b");
    desk.click("Keep");
    assert_eq!(desk.reply("input")["result"], json!({"text":"ab"}));
}

#[test]
fn stale_pointer_and_end_messages_cannot_cancel_or_choose_the_new_prompt() {
    let Some(mut desk) = Desk::open("prompts::stale_pointer_and_end_messages_cannot_cancel_or_choose_the_new_prompt") else { return };
    desk.grant(true);
    desk.prompt("old", many());
    let token = drawn(&desk.window, |cx| cx.update_main_view(|w: &mut RexWindow, _| w.overlay.as_ref().unwrap().call.token).unwrap());
    desk.event("client_prompt_ended", json!({"call_id":"old","reason":"answered"}));
    desk.prompt("new", many());
    for message in [WinMsg::DismissOverlay(token), WinMsg::ChoosePrompt(token, "k0".into()), WinMsg::ConfirmOverlay(token), WinMsg::EndPrompt(token)] {
        desk.window.messenger().send(message);
    }
    desk.event("client_prompt_ended", json!({"call_id":"old","reason":"cancelled"}));
    assert!(!visible(&desk).is_empty());
    desk.key("down");
    desk.key("enter");
    assert_eq!(desk.reply("new")["result"], json!({"ids":["k1"]}));
    desk.prompt("cancel", many());
    desk.key("escape");
    assert_eq!(desk.reply("cancel")["result"], json!({"cancelled":true}));
    assert!(desk.replies.try_recv().is_err());
}
