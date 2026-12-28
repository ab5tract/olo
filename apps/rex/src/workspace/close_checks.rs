//! No real programs. Drive the approved scope through the same queue as the UI.
use super::*;

fn tab(id: &str, panes: &[&str]) -> Value {
    let blocks: Vec<_> = panes.iter().map(|pane| json!({"block_id":pane,"creator_name":"fixture","owner":"kept"})).collect();
    let tree = panes
        .iter()
        .skip(1)
        .fold(json!({"block_id":panes[0]}), |before, id| json!({"split":{"split_id":format!("split-{id}"),"direction":"horizontal","ratio":0.5,"before":before,"after":{"block_id":id}}}));
    json!({"window_id":id,"focused_block_id":panes[0],"layers":[{"kind":"tiled","layer_id":id,"layout":tree,"blocks":blocks}]})
}

fn snapshot(tabs: bool, closed: usize, added: bool) -> SessionView {
    let mut siblings = ["a", "b"][closed..].to_vec();
    if added {
        siblings.push("new");
    }
    let windows = if tabs {
        let mut windows = vec![tab("keep", &["k"])];
        if closed == 0 {
            windows.push(tab("parent", &["a"]));
        }
        if closed < 2 {
            windows.push(tab("child", &siblings[1 - closed..]));
        }
        windows
    } else {
        siblings.insert(0, "k");
        vec![tab("keep", &siblings)]
    };
    serde_json::from_value(json!({"session_id":"s","active_window_id":"keep","revision":1 + closed + usize::from(added),"windows":windows})).unwrap()
}

async fn run(hub: &Arc<RexHub>, tabs: bool, case: &str) {
    let (ctrl, mut wire) = hub.test_requests_at(Some(31)).await;
    let (tx, mut queue) = tokio::sync::mpsc::unbounded_channel();
    let ep = RexEndpoint::Unix(PathBuf::new());
    let mut host = HostRuntime::test_connected("lab", HashMap::new());
    host.control = Some(ctrl.clone());
    host.window_tx = Some(tx);
    host.session_summaries.push(SessionSummary { session_id: "s".into(), label: "Test".into() });
    {
        let mut state = hub.state.lock().unwrap();
        state.hosts.insert("lab".into(), host);
        state.blocks.clear();
        state.subagents.entries.clear();
        if tabs {
            state.subagents.entries.push(
                serde_json::from_value(json!({
                    "host_key":"lab","session_id":"s","id":"held","window_id":"child","block_id":"b","parent_window_id":"parent",
                    "cli":"command","title":"Shell","model":"","effort":"","tab":true
                }))
                .unwrap(),
            );
        }
    }
    let mut server = snapshot(tabs, 0, false);
    hub.inner.ingest_session("lab", &ctrl, &ep, server.clone(), 1, &[]).await;
    let keeper = BlockKey { host_key: "lab".into(), session_id: "s".into(), block_id: "k".into() };
    let live = hub.state.lock().unwrap().blocks[&keeper].clone();
    let scope = if tabs { workspace::Close::OtherTabs } else { workspace::Close::OtherPanes };
    let plan = workspace::Closing::capture(&server, scope, false).unwrap();
    assert_eq!(plan.panes, ["a", "b"]);
    let response = hub.workspace_edit("lab", &server, Edit::Close(plan), None);
    let HostWindowOp::Workspace(job) = queue.try_recv().unwrap() else { panic!() };
    let worker = job.run(&hub.inner, "lab", &ctrl, &ep);
    tokio::pin!(worker);
    let mut calls = 0;
    loop {
        let (call, reply) = tokio::select! {
            _ = &mut worker => break,
            Some(rpc) = wire.recv() => rpc,
        };
        let args = &call["payload"];
        assert_eq!(args["session_id"], "s");
        if call["method"] == "session.view" {
            reply.send(json!(server)).unwrap();
            continue;
        }
        let (method, field, ids) = if tabs { ("session.close_window", "window_id", ["parent", "child"]) } else { ("block.close", "block_id", ["a", "b"]) };
        assert_eq!(call["method"], method);
        assert!(calls < 2 && (calls == 0 || !matches!(case, "added" | "event")), "Sent another close after {case}");
        assert_eq!(args[field], ids[calls]);
        calls += 1;
        if calls == 2 && case == "incomplete" {
            reply.send(json!({})).unwrap();
            continue;
        }
        server = snapshot(tabs, calls, false);
        let mut answer = json!({"revision":server.revision});
        if !tabs {
            answer["block_id"] = args["block_id"].clone();
        }
        if case == "added" {
            server = snapshot(tabs, 1, true);
        } else if case == "event" {
            // A newer event published a pane before the previous view
            // reply arrived. A tab close would take that pane with it.
            hub.inner.ingest_session("lab", &ctrl, &ep, snapshot(tabs, 1, true), 3, &[]).await;
        }
        reply.send(answer).unwrap();
    }
    let result = response.await;
    if case == "complete" {
        assert_eq!(result.unwrap()["revision"], 3);
    } else {
        let message = result.unwrap_err();
        assert!(message.contains("1 of 2") && message.contains("Undo"), "{message}");
    }
    {
        let state = hub.state.lock().unwrap();
        let after = &state.hosts["lab"].sessions["s"];
        assert_eq!(after.active_window_id.as_deref(), Some("keep"));
        assert!(after.find_block("a").is_none());
        assert_eq!(after.find_block("b").is_some(), case != "complete");
        assert_eq!(after.find_block("new").is_some(), matches!(case, "added" | "event"));
        assert!(Arc::ptr_eq(&live, &state.blocks[&keeper]));
        assert!(wire.try_recv().is_err());
    }
    if tabs && case == "incomplete" {
        hub.state.lock().unwrap().subagents.entries.clear();
        let response = hub.workspace_edit("lab", &server, Edit::Undo, None);
        let HostWindowOp::Workspace(job) = queue.try_recv().unwrap() else { panic!() };
        let mut restored = snapshot(true, 0, false);
        restored.revision = 3;
        restored.active_window_id = Some("parent".into());
        let peer = async {
            let (undo, reply) = wire.recv().await.unwrap();
            assert_eq!(undo["method"], "client.undo_close");
            reply.send(json!({"session_id":"s","window_id":"parent","block_id":"a"})).unwrap();
            let (attach, reply) = wire.recv().await.unwrap();
            assert_eq!(attach["method"], "session.attach");
            reply.send(json!({"client_id":"client","view":restored})).unwrap();
        };
        tokio::join!(job.run(&hub.inner, "lab", &ctrl, &ep), peer);
        assert_eq!(response.await.unwrap()["window_id"], "parent");
        let state = hub.state.lock().unwrap();
        let ids = restored.windows.iter().map(|w| w.window_id.clone()).collect();
        assert_eq!(state.tab_tree("lab", "s").root_ancestor("lab", "s", "child", &ids), "parent");
        assert!(state.subagents.entries.is_empty());
    }
}

#[test]
fn bulk_close_never_expands_its_scope_after_the_first_reply_and_keeps_partial_undo() {
    let Some(hub) = crate::ui::workspace_actions::transfer_fixture("hub::workspace_dispatch::close_checks::bulk_close_never_expands_its_scope_after_the_first_reply_and_keeps_partial_undo") else {
        return;
    };
    for tabs in [true, false] {
        for case in ["added", "event", "incomplete", "complete"] {
            hub.rt.block_on(async {
                tokio::time::timeout(Duration::from_secs(4), run(&hub, tabs, case)).await.unwrap();
            });
        }
    }
}
