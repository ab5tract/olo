use super::*;

#[test]
fn remote_requests_keep_sixteen_waiting_and_have_bounded_action_deadlines() {
    let hub = RexHub::test_offline(|_| {});
    hub.rt.block_on(async {
        let (control, mut replies) = hub.test_replies().await;
        {
            let mut state = hub.state.lock().unwrap();
            let mut host = HostRuntime::test_connected("local", HashMap::new());
            host.is_local = true;
            host.control = Some(control.clone());
            let mut policy = state.settings.policy_for_host("local", true);
            policy.allow_ui_remote_control = true;
            state.settings.host_policies.insert("local".into(), policy);
            state.hosts.insert("local".into(), host);
        }
        let start = |id: &str, prompt, milliseconds, expected| {
            let duration = Duration::from_millis(expected);
            let earliest = Instant::now() + duration;
            let (call, waiter) = hub.inner.start_call("local", &control, id, milliseconds, prompt).unwrap();
            let latest = Instant::now() + duration;
            assert!((earliest..=latest).contains(&call.deadline));
            assert_eq!(waiter.deadline, call.deadline);
            (call, waiter)
        };

        let (first, active) = start("first", false, 0, 10_000);
        assert!(active.previous.is_none());
        let mut queued = Vec::new();
        for i in 0..16 {
            let (ms, expected) = if i == 0 { (45_000, 30_000) } else { (12_000, 12_000) };
            let entry = start(&format!("waiting-{i}"), false, ms, expected);
            assert!(entry.1.previous.is_some());
            queued.push(entry);
        }
        assert!(hub.inner.start_call("local", &control, "overflow", 0, false).is_none());
        tokio::time::timeout(Duration::from_secs(5), async {
            let refusal = replies.recv().await.unwrap();
            assert_eq!(refusal["call_id"], "overflow");
            assert_eq!(refusal["error"]["code"], "refused");
            assert_eq!(refusal["error"]["message"], "Too many outstanding UI requests");
            assert!(refusal.get("result").is_none());
            first.perform(|| ProviderRun::done(json!(1)));
            hub.inner.complete(active, async {}).await;
            assert_eq!(replies.recv().await.unwrap(), json!({"call_id":"first","result":1}));
            let _ = queued[0].1.previous.take().unwrap().await;
        })
        .await
        .unwrap();
        assert!(hub.inner.start_call("local", &control, "first", 0, false).is_none());
        // A prompt can supply its own longer timeout. It must not wait
        // behind the action that is asking the user for a choice.
        let (_, prompt) = start("prompt", true, 45_000, 45_000);
        assert!(prompt.previous.is_none());
        assert!(replies.try_recv().is_err());
    });
}
