//! Replay Sam's first movement check through the editing client.

use otalk_tools::{Client, Response};
use serde_json::json;

#[test]
fn the_client_holds_each_arrow_until_sam_reaches_the_first_ring_and_turns_back() -> anyhow::Result<()> {
    let profile = tempfile::tempdir()?;
    let registry = otalk_package::Registry::new(profile.path());
    let draft = registry.propose(otalk_examples::demo("sam")?)?;
    otalk_tools::activate(&registry, &draft, "install")?;
    let client = Client::new(profile.path());
    let steps = json!([
        {"op":"click","key":"play"},
        {"op":"hold","key":"Right","millis":320},
        {"op":"expect","key":"sam","text":"134, 298"},
        {"op":"expect","key":"rings","text":"1"},
        {"op":"hold","key":"Left","millis":160},
        {"op":"expect","key":"sam","text":"113, 298"},
        {"op":"expect","key":"rings","text":"1"}
    ]);
    let request = json!({"version":1,"id":"run","op":"preview","app":"sam","steps":steps});
    let response: Response = serde_json::from_str(&client.json(&request.to_string()))?;
    assert!(response.ok, "{:?}", response.error);
    assert_eq!(response.result["before"]["steps"], steps);
    Ok(())
}
