//! The relays area's upgrade of stored files as the node starts, with the
//! other areas that read the same folder.
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use serde_json::{Value, json};

/// A stored relay file that will not upgrade is said where the host's
/// health is read, once for the start, though two areas upgrade the
/// folder they share.
#[tokio::test(flavor = "multi_thread")]
async fn a_stored_file_that_does_not_upgrade_is_a_failure_among_the_hosts_events() {
    let dir = fresh_dir("ahjo-stuck-upgrade");
    let relays = dir.join("relays/relays");
    std::fs::create_dir_all(&relays).unwrap();
    std::fs::write(relays.join("stuck.relay.toml"), "schema = 1\nid = [").unwrap();
    let areas = [
        sessions::LISTING,
        ahjo_issue::LISTING,
        ahjo_harness::LISTING,
        ahjo_relays::LISTING,
        ahjo_host::LISTING,
    ];
    let node = Node::start_in(dir, &areas, "[host]\nsetup = \"\"\n")
        .await
        .unwrap();
    let shown = node.call("host_show", json!({"full": true})).await.unwrap();
    let stuck: Vec<&Value> = (shown["events"].as_array().unwrap().iter())
        .filter(|event| {
            event["text"]
                .as_str()
                .is_some_and(|text| text.contains("stuck.relay.toml stays as it was"))
        })
        .collect();
    assert_eq!(stuck.len(), 1, "{shown}");
    assert_eq!(stuck[0]["failure"], true);
    assert_eq!(stuck[0]["kind"], "relays");
    node.stop().await;
}
