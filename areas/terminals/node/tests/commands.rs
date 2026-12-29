//! The session tools over MCP against a real tmux on a scratch socket, on a
//! node holding only terminals. Linux and macOS only; skips without tmux
//! unless `AHJO_REQUIRE_TMUX=1`.
#![cfg(unix)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use ahjo_testkit::node::Node as TestNode;
use ahjo_testkit::tmux::{
    Server, capture, compile_program, eventually, eventually_async, runs_in, session_text,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A node with only terminals over a scratch tmux holding `alpha` at
/// 100x30, with `folder` as the launcher's one folder and `other` beside it.
struct Node {
    node: TestNode,
    folder: PathBuf,
    other: PathBuf,
    tmux: Server,
}

impl Node {
    async fn start(name: &str) -> Option<Node> {
        Node::start_with(name, "").await
    }

    /// [`Node::start`] with more of `[terminals]`.
    async fn start_with(name: &str, terminals: &str) -> Option<Node> {
        let tmux = Server::start_in(name)?;
        tmux.new_session("alpha", 100, 30);
        let (folder, other) = (tmux.dir().join("folder"), tmux.dir().join("other"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let (folder, other) = (
            folder.canonicalize().unwrap(),
            other.canonicalize().unwrap(),
        );
        let launch = tmux.dir().join("launch.conf");
        std::fs::write(&launch, format!("folder {}\n", folder.display())).unwrap();
        let config = format!(
            "[terminals]\nsocket = {:?}\nlaunch = {:?}\n{terminals}",
            tmux.socket_path(),
            launch
        );
        let node = TestNode::start(&[ahjo_terminals::LISTING], &config)
            .await
            .unwrap();
        let sessions = node.sessions();
        eventually("alpha's pane read", || {
            let text = session_text(sessions.as_ref(), "alpha")?;
            text.contains('$').then_some(())
        })
        .await;
        Some(Node {
            node,
            folder,
            other,
            tmux,
        })
    }

    fn addr(&self) -> SocketAddr {
        self.node.address()
    }

    /// One tool call's answer: the tool's JSON, or its error's message.
    async fn call(&self, tool: &str, arguments: Value) -> Result<Value, String> {
        self.node
            .call(tool, arguments)
            .await
            .map_err(|error| error.message)
    }

    async fn stop(self) {
        self.node.stop().await;
    }
}

fn session_named<'a>(sessions: &'a Value, name: &str) -> &'a Value {
    sessions["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("{name} in {sessions}"))
}

async fn post(addr: SocketAddr, body: &str, headers: &str) -> (u16, Value) {
    let (status, body) = http(addr, "POST", body, headers).await;
    let answer = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&body).unwrap_or(Value::String(body))
    };
    (status, answer)
}

async fn http(addr: SocketAddr, method: &str, body: &str, headers: &str) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "{method} /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_owned())
}

/// The lifecycle, with the tools a node holding only terminals offers.
#[tokio::test(flavor = "multi_thread")]
async fn speaks_the_mcp_lifecycle_and_offers_every_session_tool() {
    let Some(node) = Node::start("lifecycle").await else {
        return;
    };
    let initialize = json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1" } },
    });
    let (status, answer) = post(node.addr(), &initialize.to_string(), "").await;
    assert_eq!(status, 200);
    assert_eq!(answer["id"], 0);
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(answer["result"]["serverInfo"]["name"], "ahjo");
    assert!(answer["result"]["capabilities"]["tools"].is_object());

    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let (status, answer) = post(node.addr(), &initialized.to_string(), "").await;
    assert_eq!(
        (status, answer),
        (202, Value::Null),
        "a notification gets no answer"
    );

    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {"_meta":{"ahjo/outputs":true}} });
    let (_, answer) = post(node.addr(), &list.to_string(), "").await;
    let names: Vec<&str> = answer["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| {
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
            tool["name"].as_str().unwrap()
        })
        .filter(|name| !ahjo_node_kit::own::COMMANDS.contains(name))
        .collect();
    assert_eq!(
        names,
        [
            "session_list_launch_flags",
            "session_list_folders",
            "launcher_list",
            "project_list",
            "session_list_windows",
            "session_list",
            "session_read",
            "session_send",
            "session_launch",
            "session_copy",
            "session_search",
            "session_send_keys",
            "session_edit",
            "session_delete",
            "session_edit_mouse",
            "session_mark_seen",
            "session_show",
            "session_wait",
            "session_reply",
            "project_search",
        ]
    );
    // `node` is taken by every tool but listed by none: an MCP client names
    // the node in the URL (`?node=`), the command line with --node.
    for tool in answer["result"]["tools"].as_array().unwrap() {
        assert!(
            tool["inputSchema"]["properties"].get("node").is_none(),
            "{tool}"
        );
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{tool}");
        assert_eq!(tool["outputSchema"]["type"], "object", "{tool}");
        assert!(!tool.to_string().contains("\"$ref\""), "{tool}");
        let name = tool["name"].as_str().unwrap();
        let error = node
            .node
            .call(name, json!({ "unknown_field": null }))
            .await
            .unwrap_err();
        assert_eq!(error.code, "invalid_argument", "{name}: {error}");
        assert!(
            error.message.contains("unknown_field") && error.message.contains("accepted fields:"),
            "{name}: {error}"
        );
    }

    let ping = json!({ "jsonrpc": "2.0", "id": "p", "method": "ping" });
    let (_, answer) = post(node.addr(), &ping.to_string(), "").await;
    assert_eq!(answer, json!({ "jsonrpc": "2.0", "id": "p", "result": {} }));

    let unknown = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                          "params": { "name": "rm_rf", "arguments": {} } });
    let (_, answer) = post(node.addr(), &unknown.to_string(), "").await;
    assert_eq!(answer["error"]["code"], -32602);

    let (_, answer) = post(node.addr(), "{nope", "").await;
    assert_eq!(answer["error"]["code"], -32700);

    let (status, _) = http(node.addr(), "GET", "", "").await;
    assert_eq!(status, 405, "the server opens no streams");

    let (status, _) = post(
        node.addr(),
        &ping.to_string(),
        "Tailscale-Funnel-Request: ?1\r\n",
    )
    .await;
    assert_eq!(status, 403, "the public door is other until it has OAuth");
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_sessions_and_reads_a_screen() {
    let Some(node) = Node::start("read").await else {
        return;
    };
    node.tmux
        .run(&["send-keys", "-t", "alpha", "echo screen-$((6*7))", "Enter"]);

    let sessions = node.call("session_list", json!({})).await.unwrap();
    assert_eq!(sessions["node"], node.node.id());
    let alpha = session_named(&sessions, "alpha");
    assert_eq!(alpha["panes"][0]["cols"], 100);
    assert_eq!(alpha["panes"][0]["rows"], 30);
    let windows = node
        .call("session_list_windows", json!({"session":alpha["id"]}))
        .await
        .unwrap();
    let by_name = node
        .call("session_list_windows", json!({"session":"alpha"}))
        .await
        .unwrap();
    assert_eq!(by_name, windows);
    assert_eq!(windows["windows"][0]["pane"], alpha["panes"][0]["id"]);
    assert!(!windows["windows"][0]["cwd"].as_str().unwrap().is_empty());
    assert!(
        node.call("session_list_windows", json!({"session":"missing"}))
            .await
            .is_err()
    );

    let mut screen = Value::Null;
    for _ in 0..100 {
        screen = node
            .call("session_read", json!({ "session": "alpha" }))
            .await
            .unwrap();
        if screen["text"].as_str().unwrap().contains("screen-42") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        screen["text"].as_str().unwrap().contains("screen-42"),
        "{screen}"
    );
    assert_eq!(screen["session"], alpha["id"]);
    assert_eq!(screen["pane"], alpha["panes"][0]["id"]);
    let by_id = node
        .call(
            "session_read",
            json!({ "session": alpha["id"], "pane": alpha["panes"][0]["id"] }),
        )
        .await
        .unwrap();
    assert_eq!(by_id["pane"], screen["pane"]);

    let missing = node
        .call("session_read", json!({ "session": "nobody" }))
        .await;
    assert_eq!(
        missing.unwrap_err(),
        "no session named nobody; ahjo session list shows them"
    );
    let wrong_pane = node
        .call("session_read", json!({ "session": "alpha", "pane": 99999 }))
        .await;
    assert!(wrong_pane.unwrap_err().contains("no such pane"));
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn session_list_names_the_harness_and_tracks_its_screen() {
    let Some(node) = Node::start("list-harness").await else {
        return;
    };
    // A real executable name lets tmux report the harness on both Unix platforms.
    let harness = node.tmux.dir().join("claude");
    compile_program(
        &harness,
        r#"
use std::io::{self, BufRead, Write};

fn main() {
    show("❯");
    for input in io::stdin().lock().lines() {
        match input.unwrap().trim() {
            "work" => show("✶ Working… (8s)\n❯"),
            "ask" => show("Do you want to proceed?\n❯ 1. Yes\n  2. No\n\nEsc to cancel"),
            _ => show("Ready\n❯"),
        }
    }
}

fn show(screen: &str) {
    print!("\x1b[2J\x1b[H{screen}");
    io::stdout().flush().unwrap();
}
"#,
    );
    node.tmux.run(&[
        "new-session",
        "-d",
        "-s",
        "coding",
        harness.to_str().unwrap(),
    ]);
    let sessions = node.node.sessions();
    for (input, marker, expected) in [
        (None, "❯", "idle"),
        (Some("work"), "Working…", "working"),
        (Some("ask"), "Esc to cancel", "needs-input"),
        (Some("done"), "Ready", "idle"),
    ] {
        if let Some(input) = input {
            node.tmux
                .run(&["send-keys", "-t", "coding", input, "Enter"]);
        }
        eventually(marker, || {
            session_text(sessions.as_ref(), "coding")?
                .contains(marker)
                .then_some(())
        })
        .await;
        let mut output = Vec::new();
        let args = ["list", "--json", "--node", &node.node.url()].map(str::to_owned);
        assert_eq!(
            ahjo_node_kit::cli::run("session", &args, &mut output)
                .await
                .unwrap(),
            0
        );
        let listed: Value = serde_json::from_slice(&output).unwrap();
        let coding = session_named(&listed, "coding");
        assert_eq!(coding["harness"], "claude-code", "{coding}");
        assert_eq!(coding["state"], expected, "{coding}");
        let shell = session_named(&listed, "alpha");
        assert_eq!(shell["harness"], "none", "{shell}");
        let expected = if shell["active"] == true {
            "working"
        } else {
            "idle"
        };
        assert_eq!(shell["state"], expected, "{shell}");
    }
    // By state, the total counts that state alone, on a short page too.
    for name in ["ask-b", "ask-c"] {
        let program = harness.to_str().unwrap();
        node.tmux.run(&["new-session", "-d", "-s", name, program]);
    }
    for name in ["coding", "ask-b", "ask-c"] {
        node.tmux.run(&["send-keys", "-t", name, "ask", "Enter"]);
        eventually("the question", || {
            session_text(sessions.as_ref(), name)?
                .contains("Esc to cancel")
                .then_some(())
        })
        .await;
    }
    let mut asked = json!({ "state": "needs-input", "limit": 2 });
    let first = node.call("session_list", asked.clone()).await.unwrap();
    assert_eq!(first["sessions"].as_array().unwrap().len(), 2, "{first}");
    assert_eq!(first["total"], 3, "{first}");
    asked["cursor"] = first["next_cursor"].clone();
    let last = node.call("session_list", asked).await.unwrap();
    assert_eq!(last["total"], 3, "{last}");
    assert!(last.get("next_cursor").is_none(), "{last}");
    let mut names: Vec<_> = [&first, &last]
        .iter()
        .flat_map(|page| page["sessions"].as_array().unwrap())
        .map(|session| session["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["ask-b", "ask-c", "coding"]);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sends_text_into_a_session() {
    let Some(node) = Node::start("send").await else {
        return;
    };
    let sent = node
        .call(
            "session_send",
            json!({ "session": "alpha", "text": "echo sent-$((6*7))" }),
        )
        .await
        .unwrap();
    assert_eq!(sent["sent"], true);
    eventually("the echo ran", || {
        capture(&node.tmux, "alpha")
            .lines()
            .any(|line| line.trim() == "sent-42")
            .then_some(())
    })
    .await;

    node.call(
        "session_send",
        json!({ "session": "alpha", "text": "unsent-line", "enter": false }),
    )
    .await
    .unwrap();
    eventually("the text typed", || {
        capture(&node.tmux, "alpha")
            .contains("unsent-line")
            .then_some(())
    })
    .await;
    assert!(!capture(&node.tmux, "alpha").contains("unsent-line: not found"));
    node.stop().await;
}

/// ahjo-zj1r: an agent quits between a list that names it and the send that
/// is for it. The shell it leaves runs nothing, unless the text is for a shell.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_for_an_agent_alone_is_refused_once_it_has_quit() {
    let Some(node) = Node::start("send-agent-only").await else {
        return;
    };
    let agent = node.tmux.dir().join("claude");
    compile_program(
        &agent,
        r#"
fn main() {
    println!("reading");
    for line in std::io::stdin().lines() {
        match line.unwrap().trim() {
            "quit" => return,
            line => println!("took {line}"),
        }
    }
}
"#,
    );
    node.tmux
        .run(&["send-keys", "-t", "alpha", agent.to_str().unwrap(), "Enter"]);
    eventually("the agent", || {
        capture(&node.tmux, "alpha")
            .contains("reading")
            .then_some(())
    })
    .await;
    let send = async |text: &str, agent_only: bool| {
        let send = json!({ "session": "alpha", "text": text, "agent_only": agent_only });
        node.node.call("session_send", send).await
    };
    send("a note", true).await.unwrap();
    eventually("the note", || {
        capture(&node.tmux, "alpha")
            .contains("took a note")
            .then_some(())
    })
    .await;

    node.tmux
        .run(&["send-keys", "-t", "alpha", "quit", "Enter"]);
    eventually("the shell", || {
        (node.tmux.display("alpha", "#{pane_current_command}") != "claude").then_some(())
    })
    .await;
    let ran = node.tmux.dir().join("ran");
    let line = format!("touch '{}'", ran.display());
    let error = send(&line, true).await.unwrap_err();
    assert_eq!(error.code, "no_agent", "{error}");
    assert!(!capture(&node.tmux, "alpha").contains("touch"));
    assert!(!ran.exists());
    send(&line, false).await.unwrap();
    eventually("the shell runs what is for it", || {
        ran.exists().then_some(())
    })
    .await;
    node.stop().await;
}

/// Text longer than the node's threshold reaches the pane as one line naming
/// a file in the node's `sends` folder, which holds the text whole; text at
/// the threshold is pasted itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_longer_than_the_threshold_goes_as_a_file() {
    let Some(node) = Node::start_with("send-file", "send_file_above_kib = 1\n").await else {
        return;
    };
    let long: String = (0..60)
        .map(|i| format!("line {i} of a long brief\n"))
        .collect();
    assert!(long.len() > 1024);
    node.call(
        "session_send",
        json!({ "session": "alpha", "text": long, "enter": false }),
    )
    .await
    .unwrap();
    let sends = node.node.dir().join("sends");
    let line = eventually("the line naming the file", || {
        let screen = capture(&node.tmux, "alpha").replace('\n', "");
        screen.contains("message.txt").then_some(screen)
    })
    .await;
    assert!(
        !line.contains("line 3 of"),
        "the text itself is not pasted: {line}"
    );
    assert!(line.contains("60 lines"), "{line}");
    let written: Vec<_> = std::fs::read_dir(&sends).unwrap().collect();
    assert_eq!(written.len(), 1, "one folder per send");
    let file = written[0].as_ref().unwrap().path().join("message.txt");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), long);
    // The pane wraps the line; its path is there whole once joined.
    assert!(line.contains(&file.display().to_string()), "{line}");

    node.tmux.run(&["send-keys", "-t", "alpha", "C-u"]);
    let short = "x".repeat(1024);
    node.call(
        "session_send",
        json!({ "session": "alpha", "text": short, "enter": false }),
    )
    .await
    .unwrap();
    eventually("the text at the threshold pasted", || {
        let screen = capture(&node.tmux, "alpha").replace('\n', "");
        screen.contains(&short).then_some(())
    })
    .await;
    assert_eq!(std::fs::read_dir(&sends).unwrap().count(), 1);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn session_read_and_send_report_the_same_tmux_blocker() {
    let Some(node) = Node::start("send-read-blocker").await else {
        return;
    };
    node.tmux.run(&["copy-mode", "-t", "alpha"]);
    let read = node
        .call("session_read", json!({"session":"alpha"}))
        .await
        .unwrap();
    assert_eq!(read["input_blocked"], "copy-mode");
    let error = node
        .node
        .call(
            "session_send",
            json!({"session":"alpha", "text":"echo should-not-appear"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "pane_input_blocked");
    assert!(error.message.contains("copy-mode"), "{error}");
    assert!(!capture(&node.tmux, "alpha").contains("should-not-appear"));
    assert_eq!(node.tmux.display("alpha", "#{pane_mode}"), "copy-mode");

    node.tmux.run(&[
        "set-hook",
        "-t",
        "alpha",
        "after-paste-buffer",
        "copy-mode -t alpha",
    ]);
    node.tmux.run(&["send-keys", "-t", "alpha", "-X", "cancel"]);
    let error = node
        .node
        .call(
            "session_send",
            json!({"session":"alpha", "text":"echo kept-as-draft"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "not_submitted");
    assert!(error.message.contains("copy-mode"), "{error}");
    node.stop().await;
}

/// Without a pane, a send and a read go to the pane the user is on,
/// not to the first window's shell, where the text would run.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_without_a_pane_goes_to_the_active_one() {
    let Some(node) = Node::start("send-active").await else {
        return;
    };
    let first = node.tmux.display("alpha:0", "#{pane_id}");
    node.tmux.run(&["new-window", "-t", "alpha"]);
    let active = node.tmux.display("alpha:1", "#{pane_id}");
    let active: u64 = active.trim_start_matches('%').parse().unwrap();
    for tries in 0.. {
        let listed = node.call("session_list", json!({})).await.unwrap();
        if session_named(&listed, "alpha")["panes"]
            .as_array()
            .unwrap()
            .len()
            == 2
        {
            break;
        }
        assert!(tries < 100, "the new window was never listed: {listed}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let read = node
        .call("session_read", json!({ "session": "alpha" }))
        .await
        .unwrap();
    assert_eq!(read["pane"], active);
    node.call(
        "session_send",
        json!({ "session": "alpha", "text": "echo went-$((6*7))" }),
    )
    .await
    .unwrap();
    eventually("the echo ran in the active window", || {
        let text = node.tmux.run(&["capture-pane", "-p", "-t", "alpha:1"]);
        text.lines()
            .any(|line| line.trim() == "went-42")
            .then_some(())
    })
    .await;
    let text = node.tmux.run(&["capture-pane", "-p", "-t", &first]);
    assert!(!text.contains("went"), "the first window got it: {text}");
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn presses_keys_reads_history_searches_and_kills() {
    let Some(node) = Node::start("send-keys").await else {
        return;
    };
    node.call(
        "session_send_keys",
        json!({ "session": "alpha", "keys": ["echo ", "keyed-$((6*7))", "Enter"] }),
    )
    .await
    .unwrap();
    eventually("the keyed echo ran", || {
        capture(&node.tmux, "alpha")
            .lines()
            .any(|line| line.trim() == "keyed-42")
            .then_some(())
    })
    .await;

    let history = node
        .call("session_read", json!({ "session": "alpha", "lines": 200 }))
        .await
        .unwrap();
    let text = history["text"].as_str().unwrap();
    assert!(text.lines().any(|line| line.trim() == "keyed-42"), "{text}");
    assert!(!text.contains('\x1b'), "plain text: {text:?}");
    let last = node
        .call("session_read", json!({ "session": "alpha", "lines": 1 }))
        .await
        .unwrap();
    assert_eq!(last["text"].as_str().unwrap().lines().count(), 1, "{last}");
    assert!(last["cut"].as_str().unwrap().contains("--all"), "{last}");

    // The explicit limit cuts a long scrollback to 200 lines and explains the cut.
    node.call(
        "session_send_keys",
        json!({ "session": "alpha", "keys": ["seq 1000 1300", "Enter"] }),
    )
    .await
    .unwrap();
    let sessions = node.node.sessions();
    eventually("the node has the last line of the long output", || {
        session_text(sessions.as_ref(), "alpha")?
            .lines()
            .any(|line| line.trim() == "1300")
            .then_some(())
    })
    .await;
    let url = node.node.url();
    let cli = async |flags: &[&str]| {
        let args: Vec<_> = ["read", "alpha", "--node", &url, "--json"]
            .into_iter()
            .chain(flags.iter().copied())
            .map(str::to_owned)
            .collect();
        let mut output = Vec::new();
        assert_eq!(
            ahjo_node_kit::cli::run("session", &args, &mut output)
                .await
                .unwrap(),
            0
        );
        serde_json::from_slice::<Value>(&output).unwrap()
    };
    let screen = cli(&[]).await;
    let text = screen["text"].as_str().unwrap();
    assert!(text.contains("1300") && !text.contains("1000"), "{text}");
    assert!(text.lines().count() <= 30, "{screen}");

    let cut = cli(&["--lines", "200"]).await;
    let text = cut["text"].as_str().unwrap();
    assert_eq!(text.lines().count(), 200, "{cut}");
    assert!(text.contains("1300") && !text.contains("1000"), "{text}");
    assert!(
        cut["cut"]
            .as_str()
            .unwrap()
            .starts_with("the newest 200 of "),
        "{cut}"
    );
    let all = cli(&["--all"]).await;
    assert!(all["text"].as_str().unwrap().contains("\n1000\n"), "{all}");
    assert!(all["cut"].is_null(), "{all}");
    let args = ["history", "alpha", "--node", &url].map(str::to_owned);
    let error = ahjo_node_kit::cli::run("session", &args, &mut Vec::new())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("history"), "{error}");
    let both = node
        .call(
            "session_read",
            json!({"session": "alpha", "lines": 200, "all": true}),
        )
        .await
        .unwrap_err();
    assert!(both.contains("give lines or all"), "{both}");

    let found = node
        .call("session_search", json!({ "query": "keyed-42" }))
        .await
        .unwrap();
    let matches = found["matches"].as_array().unwrap();
    assert!(
        matches
            .iter()
            .any(|m| m["session"] == "alpha" && m["text"].as_str().unwrap().trim() == "keyed-42"),
        "{found}"
    );
    let listed = node.call("session_list", json!({})).await.unwrap();
    let alpha = &session_named(&listed, "alpha")["id"];

    let seen = node
        .call("session_mark_seen", json!({ "session": "alpha" }))
        .await
        .unwrap();
    assert_eq!(seen["report"], false, "alpha has made no report");

    // One made at another time got its id from a tmux started again.
    let created = session_named(&listed, "alpha")["created"].as_i64().unwrap();
    let other = json!({ "session": alpha, "created": created - 1 });
    let refused = node.call("session_delete", other).await.unwrap_err();
    assert!(format!("{refused:?}").contains("is gone"), "{refused:?}");
    node.tmux.run(&["has-session", "-t", "alpha"]);

    let killed = node
        .call(
            "session_delete",
            json!({ "session": alpha, "created": created }),
        )
        .await
        .unwrap();
    assert_eq!(&killed["session"], alpha);
    eventually("alpha is gone", || {
        let listed = node
            .tmux
            .command()
            .args(["has-session", "-t", "alpha"])
            .status()
            .ok()?;
        (!listed.success()).then_some(())
    })
    .await;
    node.stop().await;
}

/// #184: a rename acts on exactly the session it names, answers once the
/// list has the new name, and refuses a name taken on its server or a
/// session the node does not hold.
#[tokio::test(flavor = "multi_thread")]
async fn renames_a_session_unless_the_name_is_taken() {
    let Some(node) = Node::start("edit").await else {
        return;
    };
    let sessions = node.node.sessions();
    node.tmux.new_session("taken", 80, 24);
    eventually("taken is listed", || {
        let listed = sessions.list();
        listed.iter().any(|s| s.name == "taken").then_some(())
    })
    .await;
    let alpha = node
        .call("session_read", json!({ "session": "alpha" }))
        .await
        .unwrap()["session"]
        .clone();
    let mut renames = sessions.renames();
    assert_eq!(renames.len(), 1, "one server: the node's own");
    let (whose, mut renames) = renames.remove(0);
    assert_eq!(whose, None);

    let renamed = node
        .call(
            "session_edit",
            json!({ "session": "alpha", "name": "omega" }),
        )
        .await
        .unwrap();
    assert_eq!(
        (&renamed["session"], &renamed["name"]),
        (&alpha, &json!("omega"))
    );
    let read = node
        .call("session_read", json!({ "session": "omega" }))
        .await
        .unwrap();
    assert_eq!(read["session"], alpha, "listed under the new name at once");
    let listed = node.call("session_list", json!({})).await.unwrap();
    let mut listed: Vec<&str> = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    listed.sort();
    assert_eq!(listed, ["omega", "taken"], "no other session renamed");
    assert_eq!(
        renames.try_recv().unwrap(),
        ("alpha".to_string(), "omega".to_string())
    );
    assert!(
        renames.try_recv().is_err(),
        "told once, though every control client heard it (#237)"
    );

    let names = || node.tmux.run(&["list-sessions", "-F", "#{session_name}"]);
    let taken = node
        .call(
            "session_edit",
            json!({ "session": "omega", "name": "taken" }),
        )
        .await
        .unwrap_err();
    assert!(taken.contains("another session is named taken"), "{taken}");
    let unknown = node
        .call(
            "session_edit",
            json!({ "session": "nobody", "name": "free" }),
        )
        .await
        .unwrap_err();
    assert!(unknown.contains("no session named nobody"), "{unknown}");
    let bad = node
        .call("session_edit", json!({ "session": "omega", "name": "a:b" }))
        .await
        .unwrap_err();
    assert!(bad.contains("letters, digits"), "{bad}");
    // ahjo-9ato: as asked by one whose list is from before tmux started again.
    for change in [json!({ "name": "free" }), json!({ "issue": "" })] {
        let mut asked = json!({ "session": alpha, "created": 1 });
        asked
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let refused = node.call("session_edit", asked).await.unwrap_err();
        assert!(refused.contains("is gone"), "{refused}");
    }
    let mut left: Vec<String> = names().lines().map(str::to_owned).collect();
    left.sort();
    assert_eq!(left, ["omega", "taken"]);
    node.stop().await;
}

/// #184: the mouse toggle sets tmux's mouse option for the whole server,
/// as CHROTE's does, and takes away tmux's right-click menus so a right
/// click reaches the app's own menu.
#[tokio::test(flavor = "multi_thread")]
async fn turns_the_mouse_on_and_off_for_the_whole_server() {
    let Some(node) = Node::start("mouse").await else {
        return;
    };
    let mouse = || node.tmux.run(&["show-options", "-gv", "mouse"]);
    let menu = || node.tmux.run(&["list-keys", "-T", "root"]);
    node.tmux
        .run(&["bind-key", "-n", "MouseDown3Pane", "display-menu", "x"]);
    assert!(menu().contains("MouseDown3Pane"));

    let on = node
        .call("session_edit_mouse", json!({ "mouse": "on" }))
        .await
        .unwrap();
    assert_eq!(
        (&on["mouse"], &on["applied"], &on["total"]),
        (&json!("on"), &json!(1), &json!(1))
    );
    assert_eq!(mouse().trim(), "on");
    assert!(!menu().contains("MouseDown3Pane"), "{}", menu());

    node.call("session_edit_mouse", json!({ "mouse": "off" }))
        .await
        .unwrap();
    assert_eq!(mouse().trim(), "off");
    let bad = node
        .node
        .call("session_edit_mouse", json!({ "mouse": "maybe" }))
        .await
        .unwrap_err();
    assert_eq!(bad.code, "invalid_argument");
    assert!(bad.message.contains("expected `on` or `off`"), "{bad}");
    assert_eq!(mouse().trim(), "off");
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn launches_an_agent_in_any_folder() {
    let Some(node) = Node::start("launch").await else {
        return;
    };
    let launched = node
        .call(
            "session_launch",
            json!({ "harness": "shell", "folder": node.folder, "name": "fresh" }),
        )
        .await
        .unwrap();
    let id = launched["session"].as_str().unwrap();
    let sessions = node.call("session_list", json!({})).await.unwrap();
    assert_eq!(
        session_named(&sessions, "fresh")["id"],
        id,
        "listed on answer"
    );
    runs_in(&node.tmux, "fresh", &node.folder).await;

    assert_eq!(node.tmux.window_size("fresh"), "200x50");
    node.call("session_launch", json!({ "harness": "shell", "folder": node.folder, "name": "sized", "cols": 91, "rows": 31 })).await.unwrap();
    assert_eq!(node.tmux.window_size("sized"), "91x31");
    assert!(
        node.call(
            "session_launch",
            json!({ "harness": "shell", "folder": node.folder, "name": "incomplete", "cols": 91 })
        )
        .await
        .is_err()
    );

    for (name, dimensions, expected) in [
        ("cli-default", vec![], "200x50"),
        ("cli-sized", vec!["--cols", "86", "--rows", "29"], "86x29"),
    ] {
        let folder = node.folder.to_str().unwrap();
        let url = node.node.url();
        let mut args = vec![
            "launch",
            folder,
            "--harness",
            "shell",
            "--name",
            name,
            "--node",
            &url,
        ];
        args.extend(dimensions);
        let args: Vec<String> = args.into_iter().map(str::to_owned).collect();
        assert_eq!(
            ahjo_node_kit::cli::run("session", &args, &mut Vec::new())
                .await
                .unwrap(),
            0
        );
        assert_eq!(node.tmux.window_size(name), expected);
    }

    // Copy uses the source's current folder and chooses its next free family name.
    // A client connecting has every session's facts read again.
    let (_client, _) = tokio_tungstenite::connect_async(node.node.ws())
        .await
        .unwrap();
    let sessions = node.node.sessions();
    eventually("fresh session facts", || {
        sessions
            .list()
            .iter()
            .find(|s| s.name == "fresh")
            .and_then(|s| s.facts.as_ref())
            .filter(|f| !f.path.is_empty())
            .map(|_| ())
    })
    .await;
    let copied = node
        .call("session_copy", json!({"session":"fresh"}))
        .await
        .unwrap();
    assert!(copied["session"].is_string());
    runs_in(&node.tmux, "fresh-2", &node.folder).await;

    // No permissions in Ahjo: any folder the node's user reaches will do.
    node.call(
        "session_launch",
        json!({ "harness": "shell", "folder": node.other, "name": "outside" }),
    )
    .await
    .unwrap();
    runs_in(&node.tmux, "outside", &node.other).await;
    let unknown = node
        .call(
            "session_launch",
            json!({ "harness": "nope", "folder": node.folder, "name": "bad" }),
        )
        .await;
    let unknown = unknown.unwrap_err();
    assert!(unknown.contains("no harness"), "{unknown}");
    // It names the ones there are.
    assert!(unknown.contains("ahjo session launch --help"), "{unknown}");
    let names = node.tmux.run(&["list-sessions", "-F", "#{session_name}"]);
    assert!(!names.contains("bad"), "{names}");
    node.stop().await;
}

/// A seat, as a relay runs its agents: created on the node's own server
/// with its environment, found by name, followed, typed into and read, its
/// program's pid known, and killed only as the session that was created.
#[tokio::test(flavor = "multi_thread")]
async fn seats_run_through_the_sessions_terminals_provide() {
    let Some(node) = Node::start("seats").await else {
        return;
    };
    let sessions = node.node.sessions();
    let spec = ahjo_term::SessionSpec {
        name: "seat".into(),
        cwd: node.folder.clone(),
        env: [("SEAT_WORD".to_string(), "kept".to_string())].into(),
        command: vec!["sh".into()],
        cols: 90,
        rows: 20,
    };
    let seat = sessions.create(spec).await.unwrap();
    assert_eq!(sessions.find("seat").await.unwrap(), Some(seat.clone()));
    assert_eq!(
        sessions.find("sea").await.unwrap(),
        None,
        "names match exactly"
    );
    sessions.verify(&seat).await.unwrap();
    let pane = seat.pane_id;
    let mut followed = eventually("the seat followed", || sessions.follow(pane)).await;
    assert!(sessions.pid(pane).await.unwrap() > 1);
    sessions
        .input(pane, b"echo seat-$SEAT_WORD\r".to_vec())
        .await
        .unwrap();
    let update = tokio::time::timeout(Duration::from_secs(5), followed.updates.recv()).await;
    assert!(
        matches!(update, Ok(Ok(_))),
        "the seat's screen changes reach it"
    );
    eventually("the seat's echo on its screen", || {
        let screen = sessions.screen(pane)?;
        (screen.rows.iter())
            .any(|row| {
                let line: String = row.iter().map(|cell| cell.text.as_str()).collect();
                line.trim() == "seat-kept"
            })
            .then_some(())
    })
    .await;
    sessions.kill(&seat).await.unwrap();
    assert!(sessions.verify(&seat).await.is_err());
    assert_eq!(sessions.find("seat").await.unwrap(), None);
    node.stop().await;
}

/// The command-line client reaches the same session operations on a test node.
#[tokio::test(flavor = "multi_thread")]
async fn cli_manages_and_reads_a_session_on_the_test_node() {
    let Some(node) = Node::start("cli-journey").await else {
        return;
    };
    let url = node.node.url();
    let run = |arguments: Vec<String>| {
        let url = url.clone();
        async move {
            let mut args = arguments;
            args.extend(["--node".into(), url, "--json".into()]);
            let mut output = Vec::new();
            assert_eq!(
                ahjo_node_kit::cli::run("session", &args, &mut output)
                    .await
                    .unwrap(),
                0
            );
            serde_json::from_slice::<Value>(&output).unwrap()
        }
    };
    run(vec![
        "launch".into(),
        node.folder.to_string_lossy().into_owned(),
        "--harness".into(),
        "shell".into(),
        "--name".into(),
        "cli-journey".into(),
    ])
    .await;
    runs_in(&node.tmux, "cli-journey", &node.folder).await;
    run(vec![
        "send".into(),
        "cli-journey".into(),
        "--text".into(),
        "echo journey-$((6*7))".into(),
    ])
    .await;
    eventually("CLI output", || {
        capture(&node.tmux, "cli-journey")
            .contains("journey-42")
            .then_some(())
    })
    .await;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let read = run(vec!["read".into(), "cli-journey".into()]).await;
        if read["text"].as_str().unwrap().contains("journey-42") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "CLI screen never caught up"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let history = run(vec!["read".into(), "cli-journey".into(), "--all".into()]).await;
    assert!(history["text"].as_str().unwrap().contains("journey-42"));
    let listed = run(vec!["list".into()]).await;
    assert_eq!(session_named(&listed, "cli-journey")["name"], "cli-journey");
    run(vec![
        "edit".into(),
        "cli-journey".into(),
        "renamed-cli".into(),
    ])
    .await;
    run(vec!["mark-seen".into(), "renamed-cli".into()]).await;
    run(vec!["delete".into(), "renamed-cli".into()]).await;
    eventually("CLI killed session", || {
        (!node
            .tmux
            .run(&["list-sessions", "-F", "#{session_name}"])
            .lines()
            .any(|s| s == "renamed-cli"))
        .then_some(())
    })
    .await;
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_launches_on_the_offered_users_scratch_server() {
    let (Some(own), Some(other)) = (
        Server::start_in("cli-own-user"),
        Server::start_in("cli-other-user"),
    ) else {
        return;
    };
    own.new_session("keep", 80, 24);
    other.new_session("other-keep", 80, 24);
    let user = ahjo_testkit::tmux::whoami();
    let launch = own.dir().join("launch.conf");
    let folder = own.dir().display().to_string();
    std::fs::write(&launch, format!("folder {folder}")).unwrap();
    let config = format!(
        "[terminals]\nsocket = {:?}\nlaunch = {:?}\nusers = {{ {user} = {:?} }}\n",
        own.socket_path(),
        launch,
        other.socket_path()
    );
    let node = TestNode::start(&[ahjo_terminals::LISTING], &config)
        .await
        .unwrap();
    let url = node.url();
    let args = [
        "launch",
        &folder,
        "--harness",
        "shell",
        "--name",
        "other-cli",
        "--user",
        &user,
        "--node",
        &url,
    ]
    .map(str::to_owned);
    assert_eq!(
        ahjo_node_kit::cli::run("session", &args, &mut Vec::new())
            .await
            .unwrap(),
        0
    );
    assert!(
        other
            .run(&["list-sessions", "-F", "#{session_name}"])
            .lines()
            .any(|s| s == "other-cli")
    );
    assert!(
        !own.run(&["list-sessions", "-F", "#{session_name}"])
            .lines()
            .any(|s| s == "other-cli")
    );
    node.stop().await;
}

/// ahjo-5cua: one server that does not answer holds up no command for the
/// others, and a command for one of its sessions says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_does_not_answer_holds_up_no_command_for_the_others() {
    let (Some(own), Some(other)) = (
        Server::start_in("silent-own"),
        Server::start_in("silent-other"),
    ) else {
        return;
    };
    own.new_session("mine", 80, 24);
    other.new_session("theirs", 80, 24);
    // Which of its panes is active only its server says.
    other.run(&["new-session", "-d", "-s", "split", "sleep 600"]);
    let asks =
        "printf 'Do you want to proceed?\\n❯ 1. Yes\\n  2. No\\n\\nEsc to cancel\\n'; sleep 600";
    other.run(&["split-window", "-t", "split", asks]);
    let config = format!(
        "[terminals]\nsocket = {:?}\nusers = {{ guest = {:?} }}\n",
        own.socket_path(),
        other.socket_path()
    );
    let node = TestNode::start(&[ahjo_terminals::LISTING], &config)
        .await
        .unwrap();
    // Longer than any of them takes, and far less than waiting for each.
    let call = async |command: &str, args: Value| {
        let answer = node.call(command, args);
        (tokio::time::timeout(Duration::from_secs(20), answer).await)
            .unwrap_or_else(|_| panic!("{command} was held up"))
    };
    let named = |answer: &Value| {
        let unlisted = answer["unlisted"].as_array().cloned().unwrap_or_default();
        let users = unlisted.iter().map(|server| server["user"].to_string());
        (
            answer["sessions"].as_array().unwrap().len(),
            users.collect::<Vec<_>>(),
        )
    };
    let before = call("session_list", json!({})).await.unwrap();
    assert_eq!(named(&before), (3, vec![]), "{before}");

    // One of its two panes asks, which its screen says once it is quiet.
    let split = |answer: &Value| {
        let sessions = answer["sessions"].as_array().unwrap().iter();
        let mut split = sessions.filter(|session| session["name"] == "split");
        split.next().unwrap()["state"].clone()
    };
    eventually_async("the question seen", async || {
        let listed = call("session_list", json!({})).await.unwrap();
        (split(&listed) == "needs-input").then_some(())
    })
    .await;
    let asking = call("session_wait", json!({})).await.unwrap();
    assert_eq!(split(&asking), "needs-input", "{asking}");

    let stopped = other.hang();
    // The first to ask finds out.
    let listed = call("session_list", json!({})).await.unwrap();
    assert_eq!(split(&listed), "needs-input", "{listed}");
    assert_eq!(named(&listed), (3, vec!["\"guest\"".into()]), "{listed}");
    let why = listed["unlisted"][0]["why"].as_str().unwrap();
    assert!(why.contains("did not answer within"), "{why}");

    // Then nobody waits for it in full again: each of these used to.
    let begun = std::time::Instant::now();
    let shown = call("session_show", json!({ "session": "mine" })).await;
    assert!(shown.unwrap().get("say").is_none());
    let send = json!({ "session": "mine", "text": "echo it-works", "enter": true });
    call("session_send", send).await.unwrap();
    let waited = call("session_wait", json!({})).await.unwrap();
    assert_eq!(named(&waited), (3, vec!["\"guest\"".into()]), "{waited}");
    // Its silence is no change to what it asks.
    assert_eq!(split(&waited), "needs-input", "{waited}");
    let searched = call("session_search", json!({ "query": "x" })).await;
    assert_eq!(searched.unwrap()["unlisted"][0]["user"], "guest");
    for (command, args) in [
        ("session_read", json!({ "session": "theirs" })),
        ("session_send", json!({ "session": "theirs", "text": "x" })),
        ("session_reply", json!({ "session": "theirs", "text": "x" })),
        ("session_list_windows", json!({ "session": "theirs" })),
        ("session_delete", json!({ "session": "theirs" })),
        (
            "session_edit",
            json!({ "session": "theirs", "name": "new" }),
        ),
        ("session_show", json!({ "session": "split" })),
    ] {
        let refused = call(command, args).await.unwrap_err().to_string();
        for part in ["the sessions of guest", "did not answer within", " s ago"] {
            assert!(refused.contains(part), "{command}: {refused}");
        }
    }
    let shown = call("session_show", json!({ "session": "theirs" })).await;
    let shown = shown.unwrap()["say"].to_string();
    assert!(shown.contains("did not answer within"), "{shown}");
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(20), "{took:?}");

    drop(stopped);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while call("session_read", json!({ "session": "theirs" }))
        .await
        .is_err()
    {
        assert!(std::time::Instant::now() < deadline, "never answered again");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let after = call("session_list", json!({})).await.unwrap();
    assert_eq!(named(&after), (3, vec![]), "{after}");
    node.stop().await;
}

/// A server that refuses is named with the time its sessions were last listed,
/// and the others' are told as they are now (ahjo-uruy).
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_cannot_be_listed_is_named_with_the_age_of_its_sessions() {
    use std::os::unix::fs::PermissionsExt;
    let (Some(own), Some(other)) = (
        Server::start_in("unlisted-own"),
        Server::start_in("unlisted-other"),
    ) else {
        return;
    };
    own.run(&["new-session", "-d", "-s", "mine", "sleep 600"]);
    other.run(&["new-session", "-d", "-s", "theirs", "sleep 600"]);
    let config = format!(
        "[terminals]\nsocket = {:?}\nusers = {{ guest = {:?} }}\n",
        own.socket_path(),
        other.socket_path()
    );
    let node = TestNode::start(&[ahjo_terminals::LISTING], &config)
        .await
        .unwrap();
    let names = |answer: &Value| -> Vec<String> {
        let sessions = answer["sessions"].as_array().unwrap().iter();
        let mut names: Vec<_> = sessions
            .map(|session| session["name"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    };
    let call = async |command: &str, args: Value| node.call(command, args).await;
    let before = call("session_list", json!({})).await.unwrap();
    assert_eq!(names(&before), ["mine", "theirs"], "{before}");
    assert!(before.get("unlisted").is_none(), "{before}");
    let now = || {
        let now = std::time::SystemTime::now();
        now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
    };
    let asked = now();

    let socket = other.socket_path().to_owned();
    let mode = |mode| std::fs::set_permissions(&socket, PermissionsExt::from_mode(mode)).unwrap();
    mode(0o000);
    own.run(&["new-session", "-d", "-s", "new", "sleep 600"]);
    let listed = call("session_list", json!({})).await.unwrap();
    let theirs = call("session_show", json!({ "session": "theirs" })).await;
    let searched = call("session_search", json!({ "query": "x" })).await;
    let waited = call("session_wait", json!({})).await;
    let missing = call("session_read", json!({ "session": "nope" })).await;
    // Nor is one said to have ended that may be there (ahjo-j474).
    let unknown = call("session_show", json!({ "session": "nope" })).await;
    let unsure = call("session_wait", json!({ "session": ["mine", "nope"] })).await;
    let mine = call("session_show", json!({ "session": "mine" })).await;
    mode(0o700);
    let age = "the sessions of guest could not be listed";
    for unknown in [unknown, unsure] {
        let unknown = unknown.unwrap_err().to_string();
        for part in ["it is not known whether", age, "last were ", " s ago"] {
            assert!(unknown.contains(part), "{unknown}");
        }
    }
    // What is still known of it is told with its age; else that it is not known.
    let said = match theirs {
        Ok(shown) => {
            assert_ne!(shown["state"], "gone", "{shown}");
            shown["say"].to_string()
        }
        Err(error) => error.to_string(),
    };
    assert!(said.contains(age) && said.contains(" s ago"), "{said}");
    let mine = mine.unwrap();
    assert!(mine.get("say").is_none(), "{mine}");
    assert_eq!(names(&listed), ["mine", "new", "theirs"], "{listed}");
    for answer in [&listed, &searched.unwrap(), &waited.unwrap()] {
        let unlisted = answer["unlisted"].as_array().unwrap();
        assert_eq!(unlisted.len(), 1, "{answer}");
        assert_eq!(unlisted[0]["user"], "guest", "{answer}");
        assert!(!unlisted[0]["why"].as_str().unwrap().is_empty());
        let last = unlisted[0]["last_listed"].as_u64().unwrap();
        assert!((asked - 5..=now()).contains(&last), "{answer}");
    }
    let missing = missing.unwrap_err().to_string();
    assert!(
        missing.contains("the sessions of guest could not be listed"),
        "{missing}"
    );
    let after = call("session_list", json!({})).await.unwrap();
    assert!(after.get("unlisted").is_none(), "{after}");
    let ended = call("session_show", json!({ "session": "nope" })).await;
    assert_eq!(ended.unwrap()["state"], "gone");
    let ended = call("session_wait", json!({ "session": ["nope"] })).await;
    assert_eq!(ended.unwrap()["sessions"][0]["state"], "gone");
    // Several of one name are not none.
    own.run(&["new-session", "-d", "-s", "theirs", "sleep 600"]);
    let several = call("session_show", json!({ "session": "theirs" })).await;
    let several = several.unwrap_err().to_string();
    assert!(several.contains("several sessions"), "{several}");
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn launcher_lists_accessible_folders_and_explains_missing_ones() {
    let Some(node) = Node::start("launcher-folders").await else {
        return;
    };
    std::fs::create_dir(node.other.join("inside")).unwrap();
    let project = node.folder.join("project");
    std::fs::create_dir_all(project.join(".beads")).unwrap();
    std::fs::write(project.join(".beads/metadata.json"), "{}").unwrap();
    let projects = node.call("project_list", json!({})).await.unwrap();
    let listed = projects["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == project.to_string_lossy().as_ref())
        .unwrap_or_else(|| panic!("{projects}"));
    // A test's node has no bd of the user's: one that names none is
    // refused it, and the store says it could not be read.
    assert_eq!(listed["name"], "project");
    assert!(
        listed["unreadable"]
            .as_str()
            .unwrap()
            .contains("bd-is-a-stand-in-in-tests"),
        "{listed}"
    );

    let answer = node
        .call("session_list_folders", json!({"path":node.other}))
        .await
        .unwrap();
    assert!(
        answer["folders"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "inside")
    );
    let error = node
        .call(
            "session_list_folders",
            json!({"path":node.other.join("missing")}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("Cannot list"), "{error}");
    let error = node
        .call("session_list_folders", json!({"path":"relative"}))
        .await
        .unwrap_err();
    assert!(error.contains("absolute"), "{error}");
    node.stop().await;
}

/// Starts `name` on the test's server, 100 columns by 30 rows, running
/// `script`, and waits until the node shows `shows` on its screen.
async fn run_script(node: &Node, name: &str, script: &str, shows: &str) {
    let new = ["new-session", "-d", "-x", "100", "-y", "30", "-s", name];
    node.tmux.run(&[&new[..], &["bash", "-c", script]].concat());
    shown(node, name, shows).await;
}

/// Waits until `name`'s screen has `text`, and answers `session_show`.
async fn shown(node: &Node, name: &str, text: &str) -> Value {
    eventually_async(&format!("{text} on {name}'s screen"), async || {
        let shown = node.call("session_show", json!({ "session": name })).await;
        shown.ok().filter(|shown| {
            let screen = shown["screen"].as_str();
            screen.is_some_and(|screen| screen.contains(text))
        })
    })
    .await
}

/// A cursor goes on with the lines it was given for, and with no others:
/// another session's, a restarted pane's, or those that stand in its place
/// once the oldest went (ahjo-8zt8.10).
#[tokio::test(flavor = "multi_thread")]
async fn a_cursor_is_refused_once_its_lines_are_not_there() {
    let Some(node) = Node::start("read-cursor").await else {
        return;
    };
    node.tmux.run(&["set-option", "-g", "history-limit", "100"]);
    let script = "for n in $(seq 80); do echo \"row $n\"; done; read -r; \
                  for n in $(seq 81 200); do echo \"row $n\"; done; sleep 600";
    for name in ["one", "two"] {
        run_script(&node, name, script, "row 80").await;
    }
    let read = async |name: &str, cursor: &Value| {
        let part = json!({ "session": name, "lines": 10, "cursor": cursor });
        node.call("session_read", part).await
    };
    let start = json!({ "session": "one", "lines": 10 });
    let last = node.call("session_read", start.clone()).await.unwrap();
    let cursor = &last["next_cursor"];
    let above = read("one", cursor).await.unwrap();
    assert!(
        above["text"].as_str().unwrap().ends_with("row 70"),
        "{above}"
    );
    let refused = |answer: Result<Value, String>| {
        let error = answer.unwrap_err();
        assert!(error.contains("start again without cursor"), "{error}");
    };
    refused(read("two", cursor).await);

    // Lines above the history's limit go, and others stand where they did.
    node.tmux.run(&["send-keys", "-t", "one", "Enter"]);
    shown(&node, "one", "row 200").await;
    refused(read("one", cursor).await);

    let last = node.call("session_read", start).await.unwrap();
    let other = "for n in $(seq 200); do echo \"new $n\"; done; sleep 600";
    let respawn = ["respawn-pane", "-k", "-t", "one", "bash", "-c", other];
    node.tmux.run(&respawn);
    shown(&node, "one", "new 200").await;
    refused(read("one", &last["next_cursor"]).await);
    node.stop().await;
}

/// Rows of the screen that `session_show` left out are said to be there on
/// the alternate screen too, though nothing is above it.
#[tokio::test(flavor = "multi_thread")]
async fn session_show_says_what_it_left_out_of_an_alternate_screen() {
    let Some(node) = Node::start("show-alternate").await else {
        return;
    };
    let script =
        "printf '\\033[?1049h\\033[H'; for n in $(seq 25); do echo \"row $n\"; done; sleep 600";
    run_script(&node, "full", script, "row 25").await;
    let show = async |lines: u32| {
        let shown = node
            .call("session_show", json!({ "session": "full", "lines": lines }))
            .await
            .unwrap();
        shown["above"].as_str().unwrap().to_owned()
    };
    let above = show(5).await;
    assert!(above.starts_with("20 more lines of this screen"), "{above}");
    let (_, call) = above.split_once("session_read ").expect(&above);
    let mut call = serde_json::Deserializer::from_str(call).into_iter::<Value>();
    let read = node
        .call("session_read", call.next().unwrap().unwrap())
        .await;
    let read = read.unwrap();
    assert!(
        read["text"].as_str().unwrap().starts_with("row 1\n"),
        "{read}"
    );
    assert!(show(40).await.starts_with("nothing"));
    node.stop().await;
}

/// The number a caller gives chooses the option it was told by that number,
/// and one that none was told by presses nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_menu_takes_only_the_numbers_it_was_told_by() {
    let Some(node) = Node::start("reply-numbers").await else {
        return;
    };
    let fixture = |name: &str| {
        let root = env!("CARGO_MANIFEST_DIR");
        format!("{root}/../../../engine/term/tests/fixtures/waiting/{name}")
    };
    let ask = |name: &str, bytes: u32| {
        format!(
            "stty -echo; cat {:?}; read -rsn{bytes} keys; clear; printf 'took %q' \"$keys\"; sleep 600",
            fixture(name)
        )
    };
    let reply = async |session: &str, text: &str| {
        let args = json!({ "session": session, "text": text });
        node.call("session_reply", args).await
    };
    run_script(&node, "ten", &ask("numbered-ten.txt", 1), "Option 10").await;
    let asked = shown(&node, "ten", "Option 10").await;
    let said = asked["say"].as_str().unwrap();
    assert!(
        said.contains("9 Option 9") && !said.contains("10 Option 10"),
        "{said}"
    );
    assert!(said.contains("session_send_keys"), "{said}");
    let refused = reply("ten", "10").await.unwrap_err();
    assert!(refused.contains("session_send_keys"), "{refused}");
    reply("ten", "9").await.unwrap();
    shown(&node, "ten", "took 9").await;

    // The third row may be an option or the second's end.
    run_script(
        &node,
        "unclear",
        &ask("unnumbered-wrapped.txt", 3),
        "now on",
    )
    .await;
    let asked = shown(&node, "unclear", "now on").await;
    let said = asked["say"].as_str().unwrap();
    assert!(
        !said.contains("Options:") && said.contains("by hand"),
        "{said}"
    );
    assert!(!said.contains("session_reply"), "{said}");
    reply("unclear", "2").await.unwrap_err();
    let screen = shown(&node, "unclear", "now on").await;
    assert!(
        !screen["screen"].as_str().unwrap().contains("took"),
        "{screen}"
    );
    node.stop().await;
}
