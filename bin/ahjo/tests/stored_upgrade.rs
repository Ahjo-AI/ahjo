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

/// One torn run file leaves the node whole: its terminals answer, its other
/// runs are read, and the torn one is named with why and stays as it is
/// (ahjo-dt1l).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_node_with_a_torn_run_file_starts_and_its_terminals_answer() {
    use ahjo_testkit::tmux::{Server, eventually, session_text};
    let Some(tmux) = Server::start_in("ahjo-torn-run") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let dir = fresh_dir("ahjo-torn-run");
    let runs = dir.join("relays/runs");
    std::fs::create_dir_all(&runs).unwrap();
    let ledger = |id: &str| {
        let event = |seq: u32, kind: &str, data: Value| {
            let mut event = json!({
                "ts": "2026-12-01T00:00:00Z", "run_id": id, "seq": seq, "type": kind,
                "actor": "user", "relay_id": "rly_a", "data": data,
            });
            if seq == 1 {
                event["schema"] = json!(4);
            }
            format!("{event}\n")
        };
        event(1, "run_started", json!({"relay_slug": "a"})) + &event(2, "run_canceled", json!({}))
    };
    std::fs::write(runs.join("run_whole.ndjson"), ledger("run_whole")).unwrap();
    let whole = ledger("run_torn");
    let torn = &whole[..whole.len() - 9];
    std::fs::write(runs.join("run_torn.ndjson"), torn).unwrap();
    let areas = [
        ahjo_terminals::LISTING,
        ahjo_issue::LISTING,
        ahjo_harness::LISTING,
        ahjo_relays::LISTING,
        ahjo_host::LISTING,
    ];
    let config = format!(
        "[terminals]\nsocket = {:?}\n[host]\nsetup = \"\"\n",
        tmux.socket_path()
    );
    let node = Node::start_in(dir, &areas, &config)
        .await
        .expect("a node with a torn run file starts");
    let sessions = node.sessions();
    eventually("the terminal answers", || {
        session_text(sessions.as_ref(), "alpha")?
            .contains('$')
            .then_some(())
    })
    .await;
    let listed = node.call("run_list", json!({})).await.unwrap().to_string();
    assert!(listed.contains("run_whole"), "{listed}");
    let torn_run = node.call("run_show", json!({"run": "run_torn"})).await;
    let why = torn_run.unwrap_err().message;
    assert!(why.contains("run_torn.ndjson, line 2, column "), "{why}");
    // It is said where the host's health is read, once.
    let shown = node.call("host_show", json!({"full": true})).await.unwrap();
    let said = (shown["events"].as_array().unwrap().iter())
        .filter(|event| {
            event["failure"] == true
                && event["kind"] == "relays"
                && event["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("run_torn"))
        })
        .count();
    assert_eq!(said, 1, "{shown}");
    let kept = node.dir().join("relays/runs/run_torn.ndjson");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), torn);
    node.stop().await;
}
