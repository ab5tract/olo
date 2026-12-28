use super::*;
use std::time::Duration;

#[path = "../../../../../crates/rex/tests/scratch/mod.rs"]
mod scratch;

#[test]
#[ignore = "uses the pinned server in OLO_REX_TEST_BUILDS in a private network namespace"]
fn stopping_a_reverse_listener_reports_an_unconfirmed_close_after_disconnection() -> scratch::Result {
    let hub = RexHub::test_offline(|_| {});
    hub.rt.block_on(Box::pin(check_stops(&hub)))
}

async fn check_stops(hub: &RexHub) -> scratch::Result {
    let root = std::path::PathBuf::from(std::env::var_os("OLO_REX_TEST_BUILDS").ok_or("Set OLO_REX_TEST_BUILDS")?);
    for build in ["1.1.0-preview.4", "1.1.0-snapshot.3930"] {
        let server = scratch::Scratch::start_with(Some(root.join(build).join("rex"))).await?.ok_or("No private server")?;
        let endpoint = RexEndpoint::Unix(server.sock.clone());
        let (other, _events) = server.connect().await?;
        for disconnect in [false, true] {
            let (control, _events) = server.connect().await?;
            let (session, _, _) = server.session(&control, "Listener stop").await?;
            control.session_attach(&session).await?;
            other.session_attach(&session).await?;
            let listen = server.dir.join(if disconnect { "interrupted" } else { "connected" });
            let target = server.dir.join("local");
            let request = Request::read(true, listen.to_str().unwrap(), target.to_str().unwrap())?;
            let handle = Box::pin(approved::open(request, control.clone(), endpoint.clone(), session.clone(), None)).await?;
            let key = BlockKey { host_key: "private".into(), session_id: session.clone(), block_id: handle.block().into() };
            hub.inner.track_listener(key.clone(), Owned { handle, instance: 1, host_id: None, error: None });
            if disconnect {
                control.close();
                tokio::time::timeout(Duration::from_secs(3), control.disconnected()).await?;
            }
            let result = hub.stop_listener(&ForwardId::Listener(key.clone()), || Ok(())).await;
            assert!(!hub.inner.listeners.lock().unwrap().contains_key(&key));
            let listed = other.session_list_blocks(&session).await?.payload;
            let remains = listed.blocks.iter().any(|block| block.block_id.as_ref() == Some(&key.block_id));
            other.session_destroy(&session).await?;
            if disconnect {
                assert!(remains, "the second connection should still see the remote listener");
                assert_eq!(result.unwrap_err(), "Rex hasn’t confirmed that the forward stopped.");
            } else {
                result?;
                assert!(!remains);
            }
            control.close();
        }
        other.close();
        eprintln!("PASS {build} acknowledged and unconfirmed listener stops");
    }
    Ok(())
}
