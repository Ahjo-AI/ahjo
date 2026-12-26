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

/// An area that cannot open what is stored for it is closed alone: the node
/// starts, its terminals answer, and the closed areas are named with why
/// wherever one asks for them (ahjo-sbb7).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_area_that_cannot_open_its_stored_data_is_closed_and_the_node_starts() {
    use ahjo_testkit::tmux::{Server, eventually, session_text};
    use std::os::unix::fs::PermissionsExt;
    let Some(tmux) = Server::start_in("ahjo-closed-area") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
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
    let rights = |path: &std::path::Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    for (broken, is_file) in [("agents", true), ("agents", false), ("relays", false)] {
        let dir = fresh_dir("ahjo-closed-area");
        let path = dir.join(broken);
        if is_file {
            std::fs::write(&path, "private").unwrap();
        } else {
            std::fs::create_dir_all(&path).unwrap();
            rights(&path, 0o000);
            if std::fs::read_dir(&path).is_ok() {
                // Root reads it all the same.
                rights(&path, 0o700);
                continue;
            }
        }
        let started = Node::start_in(dir.clone(), &areas, &config).await;
        if !is_file {
            rights(&path, 0o700);
        }
        let node = started.unwrap_or_else(|e| panic!("{broken}: the node starts: {e:#}"));
        let sessions = node.sessions();
        eventually("the terminal answers", || {
            session_text(sessions.as_ref(), "alpha")?
                .contains('$')
                .then_some(())
        })
        .await;
        let listed = node.call("area_list", json!({})).await.unwrap();
        let shown = node.call("host_show", json!({"full": true})).await.unwrap();
        for area in listed["areas"].as_array().unwrap() {
            let name = area["name"].as_str().unwrap();
            // Relays reads the saved agents too.
            let is_closed = ["harness", "relays"].contains(&name);
            assert_eq!(area["state"] == "closed", is_closed, "{broken}: {listed}");
            let events = (shown["events"].as_array().unwrap().iter())
                .filter(|event| event["failure"] == true && event["kind"] == name)
                .count();
            assert_eq!(events, usize::from(is_closed), "{broken}: {shown}");
            if is_closed {
                let why = area["why"].as_str().unwrap();
                let named = format!("`{broken}` in the node's folder ");
                assert!(why.contains(&named), "{broken}: {why}");
                assert!(!why.contains("(io)"), "{why}");
                assert!(!why.contains(dir.to_str().unwrap()), "{why}");
                assert!(!why.contains("private"), "{why}");
            }
        }
        for command in ["agent_list", "run_list"] {
            let refused = node.call(command, json!({})).await.unwrap_err();
            assert_eq!(refused.code, "area_closed", "{refused}");
            assert!(refused.message.contains(broken), "{refused}");
        }
        node.stop().await;
    }
}

/// Harness and Relays, whose stored agents fail to read once with the
/// system's own read error, open when tried again (ahjo-e5q1).
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn areas_that_fail_to_read_once_open_when_tried_again() {
    use ahjo_node_kit::{Built, Listing, Setup, Unopened};
    const MARKER: &str = "agents/.migrated";
    // Built after both have failed, so their next try finds it mended. It has
    // nothing to serve, so it closes.
    fn mend(setup: &Setup) -> anyhow::Result<Built> {
        std::fs::remove_file(setup.dir.join(MARKER))?;
        Err(Unopened::new("mender", "it is done").into())
    }
    let areas = [
        sessions::LISTING,
        ahjo_issue::LISTING,
        ahjo_harness::LISTING,
        ahjo_relays::LISTING,
        Listing {
            name: "mender",
            kinds: &[],
            commands: &[],
            build: &mend,
        },
    ];
    let dir = fresh_dir("ahjo-read-once");
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    // Reading a process's memory from its start is a read error (EIO).
    std::os::unix::fs::symlink("/proc/self/mem", dir.join(MARKER)).unwrap();
    let node = Node::start_in(dir, &areas, "").await.unwrap();
    let listed = node.call("area_list", json!({})).await.unwrap();
    for area in listed["areas"].as_array().unwrap() {
        let closed = area["name"] == "mender";
        assert_eq!(area["state"] == "closed", closed, "{listed}");
    }
    for command in ["agent_list", "run_list"] {
        node.call(command, json!({})).await.unwrap();
    }
    node.stop().await;
}

/// A second node on the same relays must not run them too: it does not start.
#[tokio::test(flavor = "multi_thread")]
async fn relays_another_node_holds_still_refuse_the_start() {
    let areas = [
        sessions::LISTING,
        ahjo_issue::LISTING,
        ahjo_harness::LISTING,
        ahjo_relays::LISTING,
    ];
    let dir = fresh_dir("ahjo-held-relays");
    let root = dir.join("relays");
    std::fs::create_dir_all(&root).unwrap();
    let held = std::fs::File::create(root.join("coordinator.lock")).unwrap();
    held.lock().unwrap();
    let Err(error) = Node::start_in(dir, &areas, "").await else {
        panic!("the node starts beside another");
    };
    let said = format!("{error:#}");
    assert!(said.contains("another coordinator owns"), "{said}");
}
