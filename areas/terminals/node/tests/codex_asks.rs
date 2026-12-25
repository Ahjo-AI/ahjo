//! Codex waits for the user and the node reports it, as Claude Code's own
//! hook does, over a real tmux with a stand-in that draws Codex's screens.
//! Alone in its binary: it points `CODEX_HOME` away from the user's. Linux
//! and macOS only; skips without tmux unless `AHJO_REQUIRE_TMUX=1`.
#![cfg(unix)]

use std::path::Path;
use std::time::{Duration, Instant};

use ahjo_terminals_contract as protocol;
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{Server as Tmux, compile_program};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// Draws the question, and after each line it reads the next screen:
/// nothing asked, the question again, and so on. It keeps what it read.
const CODEX: &str = r#"
use std::io::{BufRead, Write};
fn main() {
    let me = std::env::args().next().unwrap();
    let mut lines = std::io::stdin().lock().lines();
    let mut asks = true;
    loop {
        let question = std::fs::read_to_string(format!("{me}.screen")).unwrap();
        let screen = if asks { question.as_str() } else { "  Thank you." };
        print!("\x1b[2J\x1b[H{}", screen.replace('\n', "\r\n"));
        std::io::stdout().flush().unwrap();
        let Some(Ok(line)) = lines.next() else { return };
        let mut read = std::fs::OpenOptions::new()
            .create(true).append(true).open(format!("{me}.read")).unwrap();
        writeln!(read, "{line}").unwrap();
        asks = !asks;
    }
}
"#;

/// The next list of sessions the node sends that satisfies `check`.
async fn listed(node: &Node, what: &str, check: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let (mut ws, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut last = vec![];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(message) = tokio::time::timeout(left, ws.next()).await else {
            panic!("timed out waiting for {what}: {last:#?}");
        };
        let Message::Binary(frame) = message.expect("socket closed").unwrap() else {
            continue;
        };
        if frame[0] != protocol::SESSIONS {
            continue;
        }
        let list: Value = serde_json::from_slice(&frame[1..]).unwrap();
        last = (list.as_array().or_else(|| list["sessions"].as_array()))
            .expect("a list of sessions")
            .clone();
        if check(&last) {
            return last;
        }
    }
}

fn named<'a>(list: &'a [Value], name: &str) -> &'a Value {
    (list.iter().find(|s| s["name"] == name)).unwrap_or(&Value::Null)
}

fn asks(session: &Value) -> bool {
    session.to_string().contains("Share details.")
}

async fn start(tmux: &Tmux, launch: &Path, dir: std::path::PathBuf) -> Node {
    let config = format!(
        "[terminals]\nsocket = {:?}\nlaunch = {launch:?}\n",
        tmux.socket_path()
    );
    Node::start_in(dir, &[ahjo_terminals::LISTING], &config)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_that_asks_is_reported_where_the_launch_notifies() {
    let Some(tmux) = Tmux::start() else {
        return;
    };
    tmux.run(&["new-session", "-d", "-s", "keep"]);
    let dir = ahjo_testkit::fresh_dir("ahjo-codex-asks");
    // SAFETY: this test is alone in its binary, and sets it before any
    // thread that could read the environment starts.
    unsafe { std::env::set_var("CODEX_HOME", dir.join("no-codex")) };
    let codex = dir.join("codex");
    compile_program(&codex, CODEX);
    let screen = "../../../engine/term/tests/fixtures/waiting/codex-question-words.txt";
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(screen),
        dir.join("codex.screen"),
    )
    .unwrap();
    let launch = dir.join("launch.conf");
    let (program, folder) = (codex.display(), dir.display());
    std::fs::write(&launch, format!("harness codex {program}\nfolder {folder}")).unwrap();
    let node = start(&tmux, &launch, ahjo_testkit::fresh_dir("ahjo-node")).await;
    for (name, notify) in [("untold", false), ("told", true)] {
        let args = json!({"harness": "codex", "folder": dir, "name": name,
            "install_completion_hooks": notify});
        node.call("session_launch", args).await.unwrap();
    }

    // Nobody follows either session.
    let list = listed(&node, "the report", |list| {
        asks(named(list, "untold")) && named(list, "told")["event"].is_object()
    })
    .await;
    let event = &named(&list, "told")["event"];
    assert_eq!(event["kind"], "needs-input", "{event}");
    assert_eq!(event["summary"], "Share details.", "{event}");
    assert_eq!(event["seen"], false, "{event}");
    let untold = &named(&list, "untold")["event"];
    assert!(untold.is_null(), "it was launched without: {untold}");
    let first = event["at"].as_u64().unwrap();

    // The question takes words, which session_show says, and is answered
    // with them.
    let shown = node
        .call("session_show", json!({"session": "told"}))
        .await
        .unwrap();
    assert!(shown.to_string().contains("It takes words."), "{shown}");
    let reply = json!({"session": "told", "text": "the blue one"});
    node.call("session_reply", reply).await.unwrap();
    listed(&node, "the answer", |list| !asks_now(named(list, "told"))).await;
    let read = std::fs::read_to_string(dir.join("codex.read")).unwrap();
    assert!(read.contains("the blue one"), "{read:?}");

    // Asked again, it is news again.
    tmux.run(&["send-keys", "-t", "told", "Enter"]);
    listed(&node, "the second report", |list| {
        named(list, "told")["event"]["at"].as_u64() > Some(first)
    })
    .await;

    // A node started again finds the question it reported on screen.
    let after = ahjo_testkit::fresh_dir("ahjo-node");
    let kept = after.join("agent-hooks");
    std::fs::create_dir_all(&kept).unwrap();
    for file in std::fs::read_dir(node.dir().join("agent-hooks")).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), kept.join(file.file_name())).unwrap();
    }
    node.stop().await;
    let node = start(&tmux, &launch, after).await;
    listed(&node, "the question", |list| {
        asks_now(named(list, "told")) && asks_now(named(list, "untold"))
    })
    .await;
    // The report would follow the question at once.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let list = listed(&node, "the list", |_| true).await;
    let event = &named(&list, "told")["event"];
    assert!(event.is_null(), "reported before the restart: {event}");

    // An answer someone has begun to write is left to them.
    let begun = "../../../engine/term/tests/fixtures/waiting/codex-form.txt";
    let begun = Path::new(env!("CARGO_MANIFEST_DIR")).join(begun);
    std::fs::copy(begun, dir.join("codex.screen")).unwrap();
    tmux.run(&["send-keys", "-t", "told", "Enter", "Enter"]);
    listed(&node, "the form", |list| {
        named(list, "told")
            .to_string()
            .contains("Complete your order")
    })
    .await;
    let read = || std::fs::read_to_string(dir.join("codex.read")).unwrap();
    let before = read();
    for text in ["1", "y", "the blue one"] {
        let reply = json!({"session": "told", "text": text});
        let refused = node.call("session_reply", reply).await.unwrap_err();
        let said = format!("{refused:?}");
        assert!(said.contains("begun to write"), "{text}: {said}");
    }
    assert_eq!(read(), before);

    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

/// Whether the list says it waits, whatever was reported.
fn asks_now(session: &Value) -> bool {
    let mut session = session.clone();
    session.as_object_mut().map(|s| s.remove("event"));
    asks(&session)
}
