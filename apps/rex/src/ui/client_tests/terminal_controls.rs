//! Terminal commands in the isolated workspace. The transcript uses
//! the demo viewer, with two matches separated by several pages.
use super::*;
use crate::hub::BlockRuntime;

fn shell(test: &str) -> Option<(Desk, Arc<Mutex<BlockRuntime>>)> {
    let desk = Desk::open_otalk(&format!("terminal_controls::{test}"))?;
    let block = select_copy_test_pane(&desk);
    drawn(&desk.window, |_| ());
    Some((desk, block))
}

fn redraw(desk: &Desk) {
    drawn(&desk.window, |cx| cx.update_main_view(|v: &mut RexWindow, cx| v.message(WinMsg::Redraw, cx)).unwrap());
    drawn(&desk.window, |_| ());
}

fn edit(desk: &Desk, id: &'static str, args: Value) -> Value {
    let run = drawn(&desk.window, move |cx| cx.update_main_view(|v: &mut RexWindow, cx| v.run_command(id, Some(args), cx)).unwrap());
    let result = desk.hub.rt.block_on(async { tokio::time::timeout(WAIT, run.finish()).await.unwrap().unwrap_or_else(|e| panic!("{id}: {}", e.message)) });
    drawn(&desk.window, |_| ());
    result
}

#[test]
fn terminal_pages_stop_at_both_ends_and_zero_keeps_the_visible_row() {
    let Some((desk, block)) = shell("terminal_pages_stop_at_both_ends_and_zero_keeps_the_visible_row") else { return };
    let rows = {
        let mut b = block.lock().unwrap();
        for n in 0..320 {
            b.terminal.vt_write(format!("entry {n:03}\r\n").as_bytes());
        }
        b.terminal.vt_write(b"live");
        b.terminal.size().1
    };
    let check = |top: u64, last: &str| {
        let b = block.lock().unwrap();
        let view = b.terminal.scrollbar();
        assert_eq!(view.offset, top);
        assert_eq!(b.terminal.viewport_row_text(0).trim_end(), format!("entry {top:03}"));
        assert_eq!(b.terminal.viewport_row_text(u32::from(rows - 1)).trim_end(), last);
    };
    let bottom = 321 - u64::from(rows);
    desk.run("client.scroll.top");
    desk.run("client.scroll.page_up");
    check(0, &format!("entry {:03}", rows - 1));
    edit(&desk, "client.scroll.lines", json!({"count":3}));
    for id in ["client.scroll.lines", "client.scroll.pages"] {
        edit(&desk, id, json!({"count":0}));
        check(3, &format!("entry {:03}", rows + 2));
    }
    desk.run("client.scroll.page_up");
    check(0, &format!("entry {:03}", rows - 1));
    desk.run("client.scroll.bottom");
    desk.run("client.scroll.page_down");
    check(bottom, "live");
    edit(&desk, "client.scroll.lines", json!({"count":-2}));
    desk.run("client.scroll.page_down");
    check(bottom, "live");
    block.lock().unwrap().terminal.vt_write(b"\r\nnew output");
    check(bottom + 1, "new output");
}

#[test]
fn find_and_page_commands_act_on_the_visible_transcript_and_leave_the_terminal_alone() {
    use olo_rex_client::activity::{BodySegment, Speaker, TranscriptEntry};
    let Some((desk, block)) = shell("find_and_page_commands_act_on_the_visible_transcript_and_leave_the_terminal_alone") else { return };
    assert!(crate::server::demo_mode());
    {
        let mut b = block.lock().unwrap();
        b.terminal.vt_write(&b"jade terminal\r\n".repeat(320));
        b.terminal.scroll_to_row(5).unwrap();
    }
    let key = drawn(&desk.window, |cx| cx.update_main_view(|v: &mut RexWindow, _| v.focused_block_key().unwrap()).unwrap());
    crate::activity_watch::open_pane_transcript(&desk.hub, &key, "Build log".into());
    let transcript = crate::activity_watch::active_transcript().unwrap();
    {
        let mut log = transcript.lock().unwrap();
        log.doc.entries = (1..=80).map(|id| match id {
            80 => TranscriptEntry::Thinking { id, summary: "Last".into(), text: "jade south".into(), timestamp: String::new() },
            _ => TranscriptEntry::Message {
                id, speaker: Speaker::Assistant, label: "Build".into(), timestamp: String::new(),
                segments: vec![BodySegment::Text(if id == 1 { "jade north".to_owned() } else { format!("log entry {id}") })],
            },
        }).collect();
        log.generation += 1;
    }
    redraw(&desk);
    let position = || drawn(&desk.window, |cx| cx.update_main_view(|view: &mut RexWindow, _| {
        let scroll = &view.transcript_scroll;
        (-f32::from(scroll.offset().y), f32::from(scroll.max_offset().height))
    }).unwrap());
    desk.run("client.scroll.top");
    let (y, max) = position();
    assert!(y.abs() < 1. && max > 0., "{y} of {max}");
    desk.run("client.scroll.page_up");
    assert!(position().0.abs() < 1.);
    desk.run("client.scroll.page_down");
    let page = position().0;
    assert!(page > 0. && page < max);
    desk.run("client.scroll.page_up");
    assert!(position().0.abs() < 1.);
    desk.run("client.scroll.bottom");
    desk.run("client.scroll.page_down");
    assert!((position().0 - max).abs() < 1.);
    assert!(transcript.lock().unwrap().follow);

    desk.run("client.find.open");
    drawn(&desk.window, |cx| cx.headless_text_input(olo_kit::TextInputEvent::Insert("jade".into())));
    let hit = |index| {
        let visible = drawn(&desk.window, move |cx| {
            let count = find_said("jade", 2, Some(index), None);
            cx.agent_nodes().iter().any(|n| n.role == "Label" && n.name.as_ref().is_some_and(|s| s.as_ref() == count))
        });
        assert!(visible, "missing Find count for hit {index}");
        let log = transcript.lock().unwrap();
        assert_eq!(log.match_idx, Some(index));
        assert_eq!(log.matches[index].entry_id, [1, 80][index]);
        assert_eq!(log.find_auto_expanded, (index == 1).then_some(80));
    };
    hit(0);
    let first = position().0;
    desk.run("client.find.next");
    hit(1);
    assert!(position().0 > first + page);
    desk.run("client.find.previous");
    hit(0);
    assert!(position().0 < page);
    desk.key("escape");
    assert!(transcript.lock().unwrap().matches.is_empty());
    let b = block.lock().unwrap();
    assert_eq!(b.search.total_matches(), 0);
    assert_eq!(b.terminal.scrollbar().offset, 5);
}
