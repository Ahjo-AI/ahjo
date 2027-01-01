//! What a chat pays for the answers it asks for most, by default: each of
//! `ASKED` through the connectors' door of a node as busy as the user's, in
//! bytes, against `answers` in `mcp_quality.json`. A default over its limit
//! fails; raise the limit there only on purpose. Each says what it left out,
//! and `full` gives what the node's own door gives everyone (ahjo-k1dq.14).

use std::net::SocketAddr;

use ahjo_testkit::tmux::{Server, write_script};
use serde_json::{Value, json};

use super::{BASELINE, Brain, fresh_node_on, post, request};

const SESSIONS: usize = 27;
const CHILDREN: usize = 22;
const OTHERS: usize = 240;
const PAGES: usize = 40;
const RUNS: usize = 60;
const FAILURES: usize = 150;
/// How many of the sessions ask for something on an ordinary day.
const ASKING: usize = 3;

/// Each command with what a chat gives it, and what its answer must be asked
/// for the rest with.
fn asked() -> [(&'static str, Value, &'static [&'static str]); 6] {
    [
        ("attention_show", json!({}), &["limit", "full"]),
        ("session_list", json!({}), &["cursor", "limit", "full"]),
        ("issue_show", json!({ "ref": EPIC }), &["limit", "full"]),
        (
            "issue_search",
            json!({ "query": "connector" }),
            &["cursor", "limit", "full"],
        ),
        (
            "brain_search",
            json!({ "query": "review agent work" }),
            &["cursor", "limit", "full"],
        ),
        (
            "brain_show",
            json!({ "slug": "how-to-review-agent-work-and-say-what-was-left-out-of-it-part-0" }),
            &["offset", "full"],
        ),
    ]
}

/// `length` characters as agents write them: quotes and new lines take two
/// bytes in an answer, and a dash three.
fn prose(length: usize) -> String {
    let said = "The connector answers a \"chat\" with what it asked for – and says what it left.\n";
    said.chars().cycle().take(length).collect()
}

/// `length` characters of short lines, as lists and code are: more bytes in an
/// answer than any page of the user's.
fn lines(length: usize) -> String {
    let said = "- \"oak\" – 3\n- \"ash\" – 5\n";
    said.chars().cycle().take(length).collect()
}

/// `length` characters of prose on one line, without quotes.
fn line(length: usize) -> String {
    prose(length).replace(['"', '\n'], "'")
}

/// The epic's id, as long as the user's.
const EPIC: &str = "app-k1dq";

/// A store as large as the user's at its worst: an epic with a long text in
/// each of its parts and many children, and a lot of other Beads, the titles
/// as long as the longest hundredth.
fn beads() -> Value {
    let bead = |id: String, title: String, more: Value| {
        let mut bead = json!({
            "id": id, "title": title, "status": "open", "priority": 2, "issue_type": "task",
            "assignee": "cc-goals-mcp-beads · claude-code · claude-opus-5-6 · medium", "labels": ["mcp", "from-review"],
            "created_at": "2026-12-01T09:00:00Z", "updated_at": "2026-12-24T09:00:00Z",
        });
        for (name, value) in more.as_object().unwrap() {
            bead[name] = value.clone();
        }
        bead
    };
    let mut beads = vec![bead(
        EPIC.into(),
        line(137),
        json!({
            "issue_type": "epic", "status": "in_progress", "priority": 1, "comment_count": 2,
            "description": prose(5_853), "design": prose(8_920), "notes": prose(29_440),
            "acceptance_criteria": prose(2_258), "close_reason": prose(3_122),
        }),
    )];
    beads.extend((1..=CHILDREN).map(|n| {
        let id = format!("{EPIC}.{n}");
        let link = json!([{ "issue_id": id, "depends_on_id": EPIC, "type": "parent-child" }]);
        let status = if n % 3 == 0 { "in_progress" } else { "open" };
        let title = format!("{n}: {}", line(137));
        let more = json!({
            "parent": EPIC, "dependencies": link, "status": status, "description": prose(700),
        });
        bead(id, title, more)
    }));
    beads.extend((2..OTHERS).map(|n| {
        let title = format!("{n}: {}", line(137));
        bead(
            format!("app-long{n}"),
            title,
            json!({ "description": prose(700) }),
        )
    }));
    beads.into()
}

/// The `n`th session's name, as long as the user's at most.
fn session(n: usize) -> String {
    format!("cc-connector-work-and-its-review-{n:02}")
}

/// Pages about one subject, each naming some of the others, with as much said
/// of each as of the user's at most.
fn pages() -> Vec<(String, String)> {
    let slug =
        |n: usize| format!("how-to-review-agent-work-and-say-what-was-left-out-of-it-part-{n}");
    let page = |n: usize| {
        let links: Vec<String> = (1..=15)
            .map(|step| format!("[[{}]]", slug((n + step) % PAGES)))
            .collect();
        let text = format!(
            "---\nkind: note\nsummary: \"How to review agent work, part {n}: {}\"\n---\n\
             # Review agent work, part {n}: {}\n\n{}\n\n{}\n",
            line(900),
            line(75),
            links.join(", "),
            lines(9_000)
        );
        (format!("knowledge/{}.md", slug(n)), text)
    };
    (0..PAGES).map(page).collect()
}

/// The ledger of the `n`th run, ended, with what it was given and gave as
/// long as the user's.
fn ledger(n: usize) -> String {
    let at = |second| format!("2026-12-{:02}T{:02}:00:{second:02}Z", n / 24 + 1, n % 24);
    let event = |seq: u64, kind: &str, data: Value| {
        json!({
            "ts": at(seq), "run_id": run(n), "seq": seq, "type": kind, "actor": "agent:cc-connector",
            "relay_id": "rly_review", "relay_rev": 3, "data": data,
        })
    };
    let input = json!({ "name": "brief", "kind": "text", "value": prose(900) });
    let output = json!({
        "name": "summary", "kind": "text", "value": prose(1_200), "card_id": "end_done",
        "port_id": "in", "attempt": 1,
    });
    let started = json!({ "relay_slug": "review-a-change", "inputs": [input] });
    let ended = json!({ "outputs": [output] });
    let (first, last) = (
        event(1, "run_started", started),
        event(2, "run_succeeded", ended),
    );
    format!("{first}\n{last}\n")
}

fn run(n: usize) -> String {
    format!("run_20261201_{n:04}")
}

/// The user's journal: a service that failed `FAILURES` times this week.
fn journal() -> String {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_micros();
    let failed = |n: usize| {
        let at = (now - 3_600_000_000 * (n as u128 + 1)).to_string();
        let entry = json!({
            "__CURSOR": format!("c{n}"), "__REALTIME_TIMESTAMP": at, "_PID": "1", "_UID": "1000",
            "MESSAGE_ID": "d9b373ed55a64feb8242e02dbe79a49c", "UNIT_RESULT": "exit-code",
            "USER_UNIT": "gallery-of-pictures.service", "USER_INVOCATION_ID": format!("i{n}"),
            "MESSAGE": line(200),
        });
        format!("{entry}\n")
    };
    (0..FAILURES).rev().map(failed).collect()
}

/// `command` as `door` answers it.
async fn read(door: SocketAddr, command: &str, arguments: &Value) -> Value {
    runs(door, "command_read", command, arguments).await
}

async fn runs(door: SocketAddr, tool: &str, command: &str, arguments: &Value) -> Value {
    let arguments = json!({ "command": command, "arguments": arguments });
    let params = json!({ "name": tool, "arguments": arguments });
    let (_, answer) = post(door, "/mcp/assistant", request("tools/call", params)).await;
    assert_eq!(answer["result"]["isError"], false, "{command}: {answer}");
    answer["result"]["structuredContent"].clone()
}

/// The agent of each of these sessions asks for something.
async fn asks(own: SocketAddr, ids: &[String]) {
    for id in ids {
        let event = format!("http://{own}/api/agent/event?session=%24{id}&event=needs-input");
        let asks = json!({ "message": line(300), "notification_type": "permission_prompt" });
        let args = [event, asks.to_string()];
        let report = move || ahjo_node_kit::hook::report(&args);
        tokio::task::spawn_blocking(report).await.unwrap();
    }
}

/// The `n`th prompt waits to be sent.
async fn waits(own: SocketAddr, n: usize) {
    let prompt = json!({
        "name": format!("{n}: {}", line(60)), "prompt": "Check", "every": 60,
        "sessions": [session(0)],
    });
    let params = json!({ "name": "scheduled_create", "arguments": prompt });
    let (_, made) = post(own, "/mcp", request("tools/call", params)).await;
    assert_eq!(made["result"]["isError"], false, "{made}");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_chat_gets_by_default_is_short_and_says_what_gives_the_rest() {
    let Some(tmux) = Server::start_in("ahjo-answers") else {
        return;
    };
    let dir = tmux.dir().to_owned();
    let (store, bin) = (dir.join("app"), dir.join("bin"));
    std::fs::create_dir_all(store.join(".beads")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(store.join(".beads/list.json"), beads().to_string()).unwrap();
    let comment = |n| json!({ "author": "me", "created_at": "2026-12-24T09:00:00Z", "text": format!("Note {n}: {}", prose(600)) });
    let comments = json!([comment(1), comment(2)]);
    std::fs::write(store.join(".beads/comments.json"), comments.to_string()).unwrap();
    write_script(
        &bin.join("bd"),
        "#!/bin/sh\nwhile [ \"${1#--}\" != \"$1\" ]; do shift; done\ncase \"$1\" in\n  list) cat .beads/list.json ;;\n  \
         comments) cat .beads/comments.json ;;\n  config) echo '{\"value\":\"app\"}' ;;\n  \
         update|dep) echo '[{}]' ;;\n  *) exit 1 ;;\nesac\n",
    );
    std::fs::write(bin.join("journal"), journal()).unwrap();
    write_script(
        &bin.join("journalctl"),
        "#!/bin/sh\ncase \"$*\" in\n  *--list-boots*) echo '[]' ;;\n  \
         *--user*MESSAGE_ID*) cat \"$(dirname \"$0\")/journal\" ;;\nesac\n",
    );
    write_script(
        &bin.join("systemctl"),
        "#!/bin/sh\n[ \"$1\" = --user ] && shift\ncase \"$1\" in\n  list-*) echo '[]' ;;\n  \
         show) shift; for a; do case \"$a\" in -*) ;; *) printf 'Id=%s\\nLoadState=loaded\\n\\n' \"$a\" ;; esac; done ;;\nesac\n",
    );
    for n in 0..SESSIONS {
        let name = session(n);
        let folder = store.to_str().unwrap();
        tmux.run(&["new-session", "-d", "-s", &name, "-c", folder, "sleep 600"]);
        let issue = format!("bead:n1:{folder}#{EPIC}.{}", n % CHILDREN + 1);
        tmux.run(&["set-option", "-t", &name, "@ahjo-issue", &issue]);
    }
    let brain = Brain::holding(&pages()).await;
    let more = format!(
        "[node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n[issue]\nprojects = [\"beads {}\"]\n{}",
        store.display(),
        brain.bridge()
    );
    let (_tmux, node) = fresh_node_on(tmux, &more);
    let (door, own) = (node.door(), node.address);
    let ledgers = node.dir().join("relays/runs");
    std::fs::create_dir_all(&ledgers).unwrap();
    for n in 0..RUNS {
        std::fs::write(ledgers.join(format!("{}.ndjson", run(n))), ledger(n)).unwrap();
    }

    for tries in 0.. {
        let listed = read(own, "session_list", &json!({})).await;
        let found = read(
            own,
            "brain_search",
            &json!({ "query": "review", "limit": 50 }),
        )
        .await;
        if listed["total"].as_u64() >= Some(SESSIONS as u64)
            && found["results"].as_array().unwrap().len() == PAGES
        {
            break;
        }
        assert!(tries < 200, "the node never read it all: {listed} {found}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let limits: Value = serde_json::from_str(BASELINE).unwrap();
    let mut over = Vec::new();
    let mut held = |name: &str, answer: &Value, of: usize| {
        let now = answer.to_string().len();
        println!("{name}: {now} bytes of {of}");
        let most = limits["answers"][name].as_u64().unwrap() as usize;
        if now > most {
            over.push(format!("{name}: {now} bytes, over {most}"));
        }
    };
    let ids: Vec<String> = (read(own, "session_list", &json!({})).await["sessions"]
        .as_array()
        .unwrap()
        .iter())
    .map(|session| session["id"].as_str().unwrap()[1..].to_owned())
    .collect();

    // An ordinary day, whose answers have a limit of their own: at that of
    // the worst day they could double unseen.
    asks(own, &ids[..ASKING]).await;
    waits(own, 0).await;
    for command in ["attention_show", "session_list"] {
        let short = read(door, command, &json!({})).await;
        let whole = read(own, command, &json!({})).await;
        let name = format!("{command}, ordinary");
        held(&name, &short, whole.to_string().len());
    }

    // The worst: each agent asks for something, and more prompts wait.
    asks(own, &ids[ASKING..]).await;
    for n in 1..4 {
        waits(own, n).await;
    }
    for (command, arguments, ways) in asked() {
        let short = read(door, command, &arguments).await;
        let mut full = arguments.clone();
        full["full"] = true.into();
        let (full, whole) = (
            read(door, command, &full).await,
            read(own, command, &arguments).await,
        );
        held(command, &short, whole.to_string().len());
        let said = short["shortened"].as_str().unwrap_or_default();
        for way in ways {
            assert!(said.contains(way), "{command} names no {way}: {said}");
        }
        assert!(whole.get("shortened").is_none(), "{command}: {whole}");
        match command {
            // A page of them, whatever full says; and the time it was read.
            "session_list" => assert_eq!(full["sessions"][0], whole["sessions"][0]),
            "attention_show" => assert_eq!(full["issues"], whole["issues"]),
            _ => assert_eq!(full, whole, "{command}"),
        }
    }

    // The newest of the runs and of what happened on the machine, and how
    // many more there are (ahjo-90yz).
    let short = runs(door, "command_read", "run_list", &json!({})).await;
    let whole = runs(own, "command_read", "run_list", &json!({})).await;
    held("run_list", &short, whole.to_string().len());
    let all = whole["runs"].as_array().unwrap();
    assert_eq!((all.len(), &short["total"]), (RUNS, &json!(RUNS)));
    let page = short["runs"].as_array().unwrap();
    assert_eq!(page[0]["run_id"], run(RUNS - 1).as_str());
    let said = short["shortened"].as_str().unwrap();
    let left = format!("{} older runs", RUNS - page.len());
    for way in [&*left, "next_cursor as cursor", "limit", "full"] {
        assert!(said.contains(way), "run_list names no {way}: {said}");
    }
    let full = runs(door, "command_read", "run_list", &json!({ "full": true })).await;
    assert_eq!(full, whole);

    let kinds = json!({ "kinds": ["failure"] });
    let short = runs(door, "command_read", "event_list", &kinds).await;
    let whole = runs(own, "command_read", "event_list", &kinds).await;
    held("event_list", &short, whole.to_string().len());
    let page = short["events"].as_array().unwrap();
    assert_eq!(page[..], whole["events"].as_array().unwrap()[..page.len()]);
    assert_eq!(whole["events"].as_array().unwrap().len(), FAILURES);
    assert_eq!(short["left_out"], FAILURES - page.len());
    let said = short["shortened"].as_str().unwrap();
    for way in [
        &*format!("{} older", FAILURES - page.len()),
        "limit",
        "until",
    ] {
        assert!(said.contains(way), "event_list names no {way}: {said}");
    }
    assert!(whole.get("shortened").is_none(), "{whole}");

    // A change to an issue answers a chat with as little of it (ahjo-v6a1).
    for (command, arguments) in [
        (
            "issue_edit",
            json!({ "ref": EPIC, "status": "in_progress", "notes": prose(29_440) }),
        ),
        ("issue_comment", json!({ "ref": EPIC, "text": prose(600) })),
        (
            "issue_link",
            json!({ "ref": EPIC, "to": "app-long9", "type": "related" }),
        ),
    ] {
        let short = runs(door, "command_change", command, &arguments).await;
        let whole = runs(own, "command_change", command, &arguments).await;
        held(command, &short, whole.to_string().len());
        let said = short["shortened"].as_str().unwrap_or_default();
        for way in ["by issue_show", "limit", "full"] {
            assert!(said.contains(way), "{command} names no {way}: {said}");
        }
        assert!(whole.get("shortened").is_none(), "{command}: {whole}");
        let mut full = arguments.clone();
        full["full"] = true.into();
        let full = runs(door, "command_change", command, &full).await;
        assert_eq!(full, whole, "{command}");
    }

    // What the ahjo-swarm skill says of everybody else, by its own examples.
    let run = |more: &str| {
        let url = format!("http://{own}");
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_ahjo"));
        command.args(["issue", "show", EPIC, "--json", "--node", &url]);
        let out = command.args(more.split_whitespace()).output().unwrap();
        assert!(out.status.success(), "{more}: {out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert!(run("").get("shortened").is_none());
    assert!(run("--no-full")["shortened"].is_string());
    let three = run("--limit 3");
    assert_eq!(three["family"].as_array().unwrap().len(), 3, "{three}");
    assert!(three["shortened"].is_string(), "{three}");

    assert!(
        over.is_empty(),
        "what a chat gets by default grew past `answers` in tests/mcp_quality.json:\n{}",
        over.join("\n")
    );
}
