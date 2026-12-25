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

/// Each command with what a chat gives it, and what its answer must be asked
/// for the rest with.
fn asked() -> [(&'static str, Value, &'static [&'static str]); 6] {
    [
        ("attention_show", json!({}), &["limit", "full"]),
        ("session_list", json!({}), &["cursor", "limit", "full"]),
        ("issue_show", json!({ "ref": "app-1" }), &["limit", "full"]),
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
            json!({ "slug": "review-0" }),
            &["offset", "limit", "full"],
        ),
    ]
}

/// `length` characters of prose.
fn prose(length: usize) -> String {
    let said = "The connector answers a chat with what it asked for, and says what it left out. ";
    said.chars().cycle().take(length).collect()
}

/// A store like the user's: an epic with long notes and many children, and a
/// lot of other Beads.
fn beads() -> Value {
    let bead = |id: String, title: String, more: Value| {
        let mut bead = json!({
            "id": id, "title": title, "status": "open", "priority": 2, "issue_type": "task",
            "assignee": "cc-goals-mcp-beads", "labels": ["mcp"],
            "created_at": "2026-12-01T09:00:00Z", "updated_at": "2026-12-24T09:00:00Z",
        });
        for (name, value) in more.as_object().unwrap() {
            bead[name] = value.clone();
        }
        bead
    };
    let mut beads = vec![bead(
        "app-1".into(),
        "One connector surface for the inner ring".into(),
        json!({
            "issue_type": "epic", "status": "in_progress", "priority": 1, "comment_count": 2,
            "description": prose(1_044), "acceptance_criteria": prose(426), "notes": prose(8_940),
        }),
    )];
    beads.extend((1..=CHILDREN).map(|n| {
        let id = format!("app-1.{n}");
        let link = json!([{ "issue_id": id, "depends_on_id": "app-1", "type": "parent-child" }]);
        let status = if n % 3 == 0 { "in_progress" } else { "open" };
        let title = format!("The connector says what part {n} of an answer it left out, and why");
        let more = json!({
            "parent": "app-1", "dependencies": link, "status": status, "description": prose(700),
        });
        bead(id, title, more)
    }));
    beads.extend((2..OTHERS).map(|n| {
        let title = format!("A chat's connector gives what was asked for in case {n} of many");
        bead(
            format!("app-{n}"),
            title,
            json!({ "description": prose(700) }),
        )
    }));
    beads.into()
}

/// Pages about one subject, each naming some of the others.
fn pages() -> Vec<(String, String)> {
    let page = |n: usize| {
        let links: Vec<String> = (1..=15)
            .map(|step| format!("[[review-{}]]", (n + step) % PAGES))
            .collect();
        let text = format!(
            "---\nkind: note\nsummary: \"How to review agent work, part {n}: {}\"\n---\n\
             # Review agent work, part {n}\n\n{}\n\n{}\n",
            prose(200),
            links.join(", "),
            prose(7_500)
        );
        (format!("knowledge/review-{n}.md"), text)
    };
    (0..PAGES).map(page).collect()
}

/// `command` as `door` answers it, and once the node has read its store.
async fn read(door: SocketAddr, command: &str, arguments: &Value) -> Value {
    let arguments = json!({ "command": command, "arguments": arguments });
    let params = json!({ "name": "command_read", "arguments": arguments });
    let (_, answer) = post(door, "/mcp/assistant", request("tools/call", params)).await;
    assert_eq!(answer["result"]["isError"], false, "{command}: {answer}");
    answer["result"]["structuredContent"].clone()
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
        "#!/bin/sh\ncase \"$2\" in\n  list) cat .beads/list.json ;;\n  \
         comments) cat .beads/comments.json ;;\n  config) echo '{\"value\":\"app\"}' ;;\n  \
         *) exit 1 ;;\nesac\n",
    );
    for n in 0..SESSIONS {
        let name = format!("cc-connector-work-{n}");
        let folder = store.to_str().unwrap();
        tmux.run(&["new-session", "-d", "-s", &name, "-c", folder, "sleep 600"]);
    }
    let brain = Brain::holding(&pages()).await;
    let more = format!(
        "[node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n[issue]\nprojects = [\"beads {}\"]\n{}",
        store.display(),
        brain.bridge()
    );
    let (_tmux, node) = fresh_node_on(tmux, &more);
    let (door, own) = (node.door(), node.address);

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
    for (command, arguments, ways) in asked() {
        let short = read(door, command, &arguments).await;
        let mut full = arguments.clone();
        full["full"] = true.into();
        let (full, whole) = (
            read(door, command, &full).await,
            read(own, command, &arguments).await,
        );
        let (now, all) = (short.to_string().len(), whole.to_string().len());
        println!("{command}: {now} bytes of {all}");
        let most = limits["answers"][command].as_u64().unwrap() as usize;
        if now > most {
            over.push(format!("{command}: {now} bytes, over {most}"));
        }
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
    assert!(
        over.is_empty(),
        "what a chat gets by default grew past `answers` in tests/mcp_quality.json:\n{}",
        over.join("\n")
    );
}
