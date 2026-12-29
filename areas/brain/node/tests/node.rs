//! The Brain area of a node that has no brain.
use ahjo_node_kit::{NodeClient, NodeError};
use ahjo_testkit::node::Node;
use axum::http::Method;
use serde_json::json;

/// It says what it lacks, for a search with no words too.
#[tokio::test]
async fn a_node_connected_to_no_brain_says_so() {
    let node = Node::start(&[ahjo_brain::LISTING], "").await.unwrap();
    for (name, input) in [
        ("brain_search", json!({"query": "first"})),
        ("brain_search", json!({"query": " "})),
        ("brain_read", json!({"path": "notes/first.md"})),
        (
            "brain_write",
            json!({"path": "notes/first.md", "text": "# First\n", "new": true}),
        ),
        ("brain_sync", json!({})),
    ] {
        let refused = node.call(name, input).await.unwrap_err();
        assert_eq!(refused.code, "unavailable", "{name}");
        assert_eq!(refused.message, "No Ahjo Brain is connected", "{name}");
    }
    let areas = node.call("area_list", json!({})).await.unwrap();
    let lacks = &areas["areas"][0]["unset"][0];
    assert_eq!(lacks["setting"], "a connection to an Ahjo Brain", "{areas}");
    node.stop().await;
}

#[tokio::test]
async fn disabled_brain_has_no_routes_or_tools() {
    let node = Node::start(&[ahjo_brain::LISTING], "[brain]\nenabled = false\n")
        .await
        .unwrap();
    let client = NodeClient::new(Some(&format!("{}/", node.url()))).unwrap();
    let health = client
        .request(Method::GET, "/api/health", None, None)
        .await
        .unwrap()
        .0;
    assert_eq!(health["off"], json!(["brain"]));
    let missing = client
        .request(
            Method::POST,
            "/api/call/brain_search",
            Some(json!({"query":"first"})),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(
        missing.downcast_ref::<NodeError>().unwrap().status,
        axum::http::StatusCode::NOT_FOUND
    );
    let rpc = json!({"jsonrpc":"2.0", "id":1, "method":"tools/list", "params":{}});
    let tools = client
        .request(Method::POST, "/mcp", Some(rpc), None)
        .await
        .unwrap()
        .0;
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ahjo_node_kit::own::COMMANDS, "only the node's own");
    node.stop().await;
}
