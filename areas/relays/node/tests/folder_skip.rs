//! A run folder names the folders relay copies leave out, in its own
//! `.ahjo-relay-skip` (ahjo-x2lg): each step works without them, landing
//! never writes or deletes inside them, and the run says what was left out
//! and how large it was. A command step stands in for an agent.
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_relay_engine::UnavailableExecutor;
use ahjo_testkit::{node::Node, sessions};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn build(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_relays::build_with_executor(setup, Some(Box::new(UnavailableExecutor)))
}
const NO_SEATS: Listing = Listing {
    build: &build,
    ..ahjo_relays::LISTING
};
const AREAS: &[Listing] = &[sessions::LISTING, ahjo_issue::LISTING, NO_SEATS];

/// The step says whether its copy held the skipped folders, then writes
/// inside each of them and beside them.
const RELAY: &str = r#"schema = 9
id = "rel_skip"
slug = "skip"
title = "Skip"
rev = 1

[[input_card]]
id = "inp_skip"
title = "Input"
goal = "Work in the folder."
inputs = [{ name = "note", description = "Anything", kind = "text", required = true }]

[[step]]
id = "stp_work"
title = "Work"
command = 'for p in archive tmp data/tmp; do test -e "$p" && echo "copied $p"; done; mkdir -p archive tmp data/tmp; echo step > archive/new.txt; echo step > tmp/new.txt; echo step > data/tmp/new.txt; echo step > made.txt; echo step > data/kept.txt; echo done'
input = [{ id = "port_in", label = "Input" }]
output = [{ id = "port_out", label = "Output" }]

[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[wire]]
id = "w_in"
from = "inp_skip:out"
to = "stp_work:port_in"

[[wire]]
id = "w_out"
from = "stp_work:port_out"
to = "end_done:in"
"#;

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

async fn start(node: &Node, folder: &Path) -> String {
    start_relay(node, "skip", folder).await
}

async fn start_relay(node: &Node, relay: &str, folder: &Path) -> String {
    let started = node
        .call(
            "relay_run",
            json!({"relay":relay,"cwd":folder,"inputs":{"note":"go"}}),
        )
        .await
        .unwrap();
    started["run_id"].as_str().unwrap().to_owned()
}

async fn show(node: &Node, run: &str) -> Value {
    node.call("run_show", json!({"run":run,"attempts":true,"events":true}))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_s_skipped_paths_are_never_copied_or_landed_in() {
    let node = Node::start(AREAS, "").await.unwrap();
    node.call("relay_apply", json!({"document": RELAY}))
        .await
        .unwrap();
    let folder = node.dir().join("work");
    write(&folder.join("data/kept.txt"), "mine\n");
    write(&folder.join("archive/big.bin"), &"x".repeat(3000));
    write(&folder.join("archive/old/notes.txt"), "old\n");
    write(&folder.join("tmp/scratch.txt"), "scratch\n");
    write(&folder.join("data/tmp/x.txt"), "x\n");
    write(
        &folder.join(".ahjo-relay-skip"),
        "# left out of every relay copy\narchive/\ntmp\ndata/tmp\n",
    );

    let run = start(&node, &folder).await;
    let waited = node
        .call("run_wait", json!({"run":run,"until":"final","timeout":30}))
        .await
        .unwrap();
    assert_eq!(waited["outcome"], "final", "{waited}");
    let shown = show(&node, &run).await;
    assert_eq!(shown["state"]["status"], "succeeded", "{shown}");

    // The step's copy held none of the skipped folders.
    let attempt = &shown["attempts"]["steps"][0]["attempts"][0];
    let said = attempt["outputs"][0]["text"]["text"].as_str().unwrap();
    assert!(!said.contains("copied"), "{said}");
    assert!(said.contains("done"), "{said}");

    // Its work beside them landed; inside them nothing changed.
    let read = |path: &str| fs::read_to_string(folder.join(path)).unwrap();
    assert_eq!(read("made.txt"), "step\n");
    assert_eq!(read("data/kept.txt"), "step\n");
    assert_eq!(read("archive/big.bin").len(), 3000);
    assert_eq!(read("archive/old/notes.txt"), "old\n");
    assert_eq!(read("tmp/scratch.txt"), "scratch\n");
    assert_eq!(read("data/tmp/x.txt"), "x\n");
    for created in ["archive/new.txt", "tmp/new.txt", "data/tmp/new.txt"] {
        assert!(!folder.join(created).exists(), "{created} landed");
    }

    // The run says what the copy left out and how large it was.
    let events = shown["events"].as_array().unwrap();
    let skipped = events
        .iter()
        .find(|e| e["type"] == "folder_skipped")
        .unwrap_or_else(|| panic!("no folder_skipped event: {shown}"));
    assert_eq!(skipped["card_id"], "stp_work");
    let detail = skipped["detail"].as_str().unwrap();
    assert!(
        detail.contains("archive, tmp, data/tmp") && detail.contains("3.0 KB, 4 files"),
        "{detail}"
    );

    // A declaration naming a path outside the folder stops the run before
    // anything is copied.
    write(&folder.join(".ahjo-relay-skip"), "../elsewhere\n");
    let run = start(&node, &folder).await;
    let waited = node
        .call("run_wait", json!({"run":run,"timeout":30}))
        .await
        .unwrap();
    let shown = show(&node, &run).await;
    assert_eq!(shown["state"]["status"], "blocked", "{waited} {shown}");
    assert!(shown.to_string().contains("folder_skip_invalid"), "{shown}");
}

/// The step makes `data/` and writes beside and inside its skipped
/// `data/tmp`, removes `cache/` around its skipped `cache/tmp`, and stops
/// declaring anything, as an agent tidying the folder might.
const RESHAPE: &str = r#"echo > .ahjo-relay-skip; rm -rf cache; mkdir -p data/tmp; echo step > data/x.txt; echo step > data/tmp/new.txt; echo done"#;

#[tokio::test(flavor = "multi_thread")]
async fn landing_around_a_skipped_path_never_reaches_into_it() {
    let node = Node::start(AREAS, "").await.unwrap();
    let relay = RELAY
        .replace(r#"id = "rel_skip""#, r#"id = "rel_reshape""#)
        .replace(r#"slug = "skip""#, r#"slug = "reshape""#);
    let command = relay.lines().find(|l| l.starts_with("command = ")).unwrap();
    let relay = relay.replace(command, &format!("command = '{RESHAPE}'"));
    node.call("relay_apply", json!({"document": relay}))
        .await
        .unwrap();
    let folder = node.dir().join("reshape");
    write(&folder.join("cache/old.txt"), "old\n");
    write(&folder.join("cache/tmp/keep.txt"), "keep\n");
    write(&folder.join(".ahjo-relay-skip"), "data/tmp\ncache/tmp\n");

    let run = start_relay(&node, "reshape", &folder).await;
    let waited = node
        .call("run_wait", json!({"run":run,"until":"final","timeout":30}))
        .await
        .unwrap();
    assert_eq!(waited["outcome"], "final", "{waited}");
    let shown = show(&node, &run).await;
    assert_eq!(shown["state"]["status"], "succeeded", "{shown}");

    // `data/` is new: what the step made beside the skipped path landed,
    // what it made inside it did not.
    assert_eq!(
        fs::read_to_string(folder.join("data/x.txt")).unwrap(),
        "step\n"
    );
    assert!(!folder.join("data/tmp").exists(), "data/tmp landed");
    // Removing `cache/` removed what was copied of it and left the skipped
    // `cache/tmp` whole, with no conflict claimed.
    assert!(!folder.join("cache/old.txt").exists());
    assert_eq!(
        fs::read_to_string(folder.join("cache/tmp/keep.txt")).unwrap(),
        "keep\n"
    );
    // The step's edit of the declaration landed, and counts from the next
    // run; this run kept to the paths it first read.
    assert_eq!(
        fs::read_to_string(folder.join(".ahjo-relay-skip")).unwrap(),
        "\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_that_makes_a_skipped_path_s_folder_a_file_is_refused_not_lost() {
    let node = Node::start(AREAS, "").await.unwrap();
    let relay = RELAY
        .replace(r#"id = "rel_skip""#, r#"id = "rel_flatten""#)
        .replace(r#"slug = "skip""#, r#"slug = "flatten""#);
    let command = relay.lines().find(|l| l.starts_with("command = ")).unwrap();
    let relay = relay.replace(
        command,
        "command = 'rm -rf data; echo step > data; echo done'",
    );
    node.call("relay_apply", json!({"document": relay}))
        .await
        .unwrap();
    let folder = node.dir().join("flatten");
    write(&folder.join("data/kept.txt"), "mine\n");
    write(&folder.join("data/tmp/x.txt"), "x\n");
    write(&folder.join(".ahjo-relay-skip"), "data/tmp\n");

    let run = start_relay(&node, "flatten", &folder).await;
    let waited = node
        .call("run_wait", json!({"run":run,"timeout":30}))
        .await
        .unwrap();
    let shown = show(&node, &run).await;
    assert_ne!(shown["state"]["status"], "succeeded", "{waited} {shown}");
    assert!(
        shown
            .to_string()
            .contains("the folder skips a path inside it"),
        "{shown}"
    );
    assert_eq!(
        fs::read_to_string(folder.join("data/kept.txt")).unwrap(),
        "mine\n"
    );
    assert_eq!(
        fs::read_to_string(folder.join("data/tmp/x.txt")).unwrap(),
        "x\n"
    );
}
