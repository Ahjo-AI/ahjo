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
        "[terminals]\nsocket = {:?}\nlaunch = {launch:?}\nsend_file_above_kib = 1\n",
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
    // Text not meant as its answer is refused, and none of it goes in.
    let send = json!({"session": "told", "text": "carry on"});
    let refused = node.call("session_send", send).await.unwrap_err();
    assert_eq!(refused.code, "pane_input_blocked", "{refused:?}");
    assert!(refused.message.contains("Share details."), "{refused:?}");
    assert!(!dir.join("codex.read").exists(), "something was typed");
    let reply = json!({"session": "told", "text": "the blue one"});
    node.call("session_reply", reply).await.unwrap();
    listed(&node, "the answer", |list| !asks_now(named(list, "told"))).await;
    let read = std::fs::read_to_string(dir.join("codex.read")).unwrap();
    assert!(read.contains("the blue one"), "{read:?}");
    assert!(!read.contains("carry on"), "{read:?}");

    // Another program that shows the screen gets no words.
    let shows = format!("cat '{}'; exec cat", dir.join("codex.screen").display());
    tmux.run(&["new-session", "-d", "-s", "shown", &shows]);
    listed(&node, "the screen shown", |list| {
        asks_now(named(list, "shown"))
    })
    .await;
    let reply = json!({"session": "shown", "text": "rm everything"});
    let refused = node.call("session_reply", reply).await.unwrap_err();
    assert!(
        format!("{refused:?}").contains("no agent runs"),
        "{refused:?}"
    );
    let shown = tmux.run(&["capture-pane", "-p", "-t", "shown"]);
    assert!(!shown.contains("rm everything"), "{shown}");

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
    // Its follower may leave word of the last output as it goes, and what
    // tmux counts in the seconds after is then taken for a redraw. It always
    // does here, and those seconds last as long as the test (ahjo-05qj).
    let wrote = tmux.display("told", "#{window_activity}");
    let left = (wrote.parse::<u64>().unwrap() + 600).to_string();
    tmux.run(&["set-option", "-t", "told", "@ahjo-output", &wrote]);
    tmux.run(&["set-option", "-t", "told", "@ahjo-left", &left]);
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

    // Nor does a letter go into a form that may hold a draft like a list.
    let list = "  Field 1/1\n  Server: server-1\n\n  Name the steps\n\n  › 1. Build it\n    \
                2. Delete it\n\n  enter to submit | f6 to decline | esc to cancel";
    std::fs::write(dir.join("codex.screen"), list).unwrap();
    tmux.run(&["send-keys", "-t", "told", "Enter", "Enter"]);
    listed(&node, "the list", |list| {
        named(list, "told").to_string().contains("Name the steps")
    })
    .await;
    for text in ["1", "y"] {
        let reply = json!({"session": "told", "text": text});
        let refused = node.call("session_reply", reply).await.unwrap_err();
        let said = format!("{refused:?}");
        assert!(said.contains("does not show for sure"), "{text}: {said}");
    }
    let shown = tmux.run(&["capture-pane", "-p", "-t", "told"]);
    assert!(!shown.contains('y'), "{shown}");

    // A connector's form gets the value alone, whoever sends it.
    let form = "../../../engine/term/tests/fixtures/waiting/codex-form-words.txt";
    let form = Path::new(env!("CARGO_MANIFEST_DIR")).join(form);
    std::fs::copy(form, dir.join("codex.screen")).unwrap();
    tmux.run(&["send-keys", "-t", "told", "Enter", "Enter"]);
    listed(&node, "the field", |list| {
        named(list, "told").to_string().contains("Enter a name")
    })
    .await;
    let lead = json!({ ahjo_node_kit::from::META:
        { "name": "lead", "id": "$4", "harness": "openai-codex" } });
    let before = read();
    let long = json!({"session": "told", "text": "a".repeat(1100)});
    let refused = node
        .call_with_meta("session_reply", long, lead.clone())
        .await
        .unwrap_err();
    assert!(format!("{refused:?}").contains("as it is"), "{refused:?}");
    assert_eq!(read(), before);
    // The whole answer kept is of a turn before the one that asks, and goes
    // with the value, which the asking turn goes on with.
    let id = named(&listed(&node, "the list", |_| true).await, "told")["id"].clone();
    let url = format!(
        "{}/api/agent/event?session=%24{}&event=finished",
        node.url(),
        &id.as_str().unwrap()[1..]
    );
    let finished = r#"{"last-assistant-message":"The turn before."}"#;
    tokio::task::spawn_blocking({
        let url = url.clone();
        move || ahjo_node_kit::hook::report(&[url, finished.into()])
    })
    .await
    .unwrap();
    listed(&node, "the turn before", |list| {
        named(list, "told")["event"]["summary"] == "The turn before."
    })
    .await;
    let reply = json!({"session": "told", "text": "Ada"});
    node.call_with_meta("session_reply", reply, lead)
        .await
        .unwrap();
    listed(&node, "the value taken", |list| {
        !asks_field(named(list, "told"))
    })
    .await;
    assert_eq!(read(), format!("{before}Ada\n"));
    let answer = json!({"session": "told", "cursor": "answer"});
    let gone = node.call("session_read", answer).await.unwrap_err();
    assert!(format!("{gone:?}").contains("no whole answer"), "{gone:?}");

    // In Plan mode it asks as it ends its turn, and reports only the end.
    let ended = "../../../engine/term/tests/fixtures/waiting/codex-asked-in-turn.txt";
    let ended = Path::new(env!("CARGO_MANIFEST_DIR")).join(ended);
    std::fs::copy(ended, dir.join("codex.screen")).unwrap();
    tmux.run(&["send-keys", "-t", "told", "Enter"]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !(tmux.run(&["capture-pane", "-p", "-t", "told"])).contains("Which size?") {
        assert!(Instant::now() < deadline, "the turn was not drawn");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let ended = r#"{"type":"agent-turn-complete","last-assistant-message":null}"#;
    tokio::task::spawn_blocking(move || ahjo_node_kit::hook::report(&[url, ended.into()]))
        .await
        .unwrap();
    let list = listed(&node, "the question it ended with", |list| {
        named(list, "told")["event"]["summary"] == "Which size? (Small, Large)"
    })
    .await;
    assert_eq!(named(&list, "told")["event"]["kind"], "needs-input");

    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

fn asks_field(session: &Value) -> bool {
    session.to_string().contains("Enter a name")
}

/// Whether the list says it waits, whatever was reported.
fn asks_now(session: &Value) -> bool {
    let mut session = session.clone();
    session.as_object_mut().map(|s| s.remove("event"));
    asks(&session)
}
