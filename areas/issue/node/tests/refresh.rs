//! A refresh must answer from the current store, even after an earlier read:
//! a write in it, by bd or by a test itself, is seen with nothing more done.
#![cfg(unix)]

use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_testkit::beads;
use ahjo_testkit::node::Node;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{sync::OnceLock, time::Duration};
use tokio_tungstenite::tungstenite::Message;

static BD: OnceLock<String> = OnceLock::new();
fn build(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_issue::build_with(
        setup,
        ahjo_issue::Bd::new(BD.get().unwrap()).waited_for(Duration::from_secs(30)),
        ahjo_issue::Gh::default(),
    )
}
const WORK: Listing = Listing {
    build: &build,
    ..ahjo_issue::LISTING
};

fn status(value: &Value) -> &str {
    value["projects"][0]["items"][0]["status"].as_str().unwrap()
}
async fn next_status(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    expected: &str,
) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let data = ws.next().await.unwrap().unwrap().into_data();
            if data.first() == Some(&ahjo_issue_contract::SNAPSHOT) {
                let value: Value = serde_json::from_slice(&data[1..]).unwrap();
                if value["projects"][0]["items"][0]["status"] == expected {
                    return;
                }
            }
        }
    })
    .await
    .expect("the refreshed Issues snapshot");
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_list_and_page_refresh_read_the_changed_store() {
    let dir = ahjo_testkit::fresh_dir("ahjo-issue-refresh");
    beads::store(&dir, "fixture");
    for (field, text) in [
        ("title", "Task"),
        ("type", "task"),
        ("status", "open"),
        ("priority", "2"),
        ("labels", ""),
    ] {
        beads::write(&dir, &format!("fixture-1/{field}"), text);
    }
    let script = dir.join("fake-bd");
    ahjo_testkit::tmux::write_script(&script, include_str!("fixtures/work/fake-bd.sh"));
    BD.set(script.display().to_string()).unwrap();
    let config = format!(
        "[issue]\nprojects = [{:?}]\n",
        format!("beads {}", dir.display())
    );
    let node = Node::start(&[WORK], &config).await.unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    ws.next().await.unwrap().unwrap();
    ws.send(Message::Binary(vec![ahjo_issue_contract::WATCH, 1].into()))
        .await
        .unwrap();
    next_status(&mut ws, "open").await;
    assert_eq!(
        status(&node.call("issue_list", json!({"all":true})).await.unwrap()),
        "open"
    );

    // An agent closes it with bd; the next list reads it.
    let closed = std::process::Command::new(&script)
        .args(["close", "fixture-1"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(closed.status.success(), "{closed:?}");
    assert_eq!(
        status(&node.call("issue_list", json!({"all":true})).await.unwrap()),
        "closed"
    );
    next_status(&mut ws, "closed").await;
    // And the test writes in the store by itself.
    beads::write(&dir, "fixture-1/status", "in_progress");
    ws.send(Message::Binary(vec![ahjo_issue_contract::WATCH, 2].into()))
        .await
        .unwrap();
    next_status(&mut ws, "in_progress").await;
    drop(ws);
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}
