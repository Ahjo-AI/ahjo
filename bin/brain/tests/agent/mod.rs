//! The brain as an agent has it: `brain mcp`, started by a made-up client
//! with the lines the docs give, and the same tools as Swarm forwards them.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

use super::corpus::{GOOD, POLICY};
use super::{Home, NOTE, holds, in_git};

const CARE: &str = "knowledge/boats/boat-care.md";
pub(super) const TOOLS: [&str; 12] = [
    "brain_search",
    "brain_show",
    "brain_entity",
    "brain_read_source",
    "brain_map",
    "brain_ask",
    "brain_edit_page",
    "brain_write_page",
    "brain_page_history",
    "brain_propose_context",
    "brain_record_context_gap",
    "brain_ingest_source",
];

/// What each of [`TOOLS`] was called before, in the same order.
pub(super) const OLD: [&str; 12] = [
    "search",
    "show",
    "entity",
    "read_source",
    "map",
    "ask_context",
    "edit_page",
    "write_page",
    "page_history",
    "propose_context",
    "record_context_gap",
    "ingest_source",
];

/// A client that started the brain's tools as a process, as agents do.
pub(super) struct Agent {
    child: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    asked: u64,
}

impl Agent {
    pub(super) fn at(home: &Home) -> Agent {
        Agent::starts(home, &["mcp"])
    }

    fn starts(home: &Home, args: &[&str]) -> Agent {
        Agent::of(home.command(args))
    }

    /// The client that `command` is.
    pub(super) fn of(mut command: Command) -> Agent {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let to = child.stdin.take();
        let from = BufReader::new(child.stdout.take().unwrap());
        let mut agent = Agent {
            child,
            to,
            from,
            asked: 0,
        };
        let hello = agent.asks(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": "made-up", "version": "1"}}),
        );
        assert_eq!(hello["result"]["serverInfo"]["name"], "brain");
        let told = hello["result"]["instructions"].as_str().unwrap();
        holds(told, &["brain_search", "brain_show"]);
        agent.says(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        agent
    }

    pub(super) fn says(&mut self, message: &Value) {
        writeln!(self.to.as_mut().unwrap(), "{message}").unwrap();
    }

    fn asks(&mut self, method: &str, params: Value) -> Value {
        self.asked += 1;
        let id = self.asked;
        self.says(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let mut line = String::new();
        self.from.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["id"], id, "{answer}");
        answer
    }

    pub(super) fn lists(&mut self) -> Vec<Value> {
        let listed = self.asks("tools/list", json!({}));
        listed["result"]["tools"].as_array().unwrap().clone()
    }

    /// Calls a tool without waiting for its answer, and answers its id.
    pub(super) fn begins(&mut self, tool: &str, arguments: Value) -> u64 {
        self.asked += 1;
        let (id, params) = (self.asked, json!({"name": tool, "arguments": arguments}));
        self.says(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params}));
        id
    }

    /// What a call that must succeed answers.
    #[track_caller]
    pub(super) fn calls(&mut self, tool: &str, arguments: Value) -> Value {
        let answer = self.asks("tools/call", json!({"name": tool, "arguments": arguments}));
        let result = &answer["result"];
        assert_ne!(result["isError"], true, "{tool}: {answer}");
        let text = result["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap()
    }

    /// The code and the words of a call's refusal.
    #[track_caller]
    pub(super) fn refused(&mut self, tool: &str, arguments: Value) -> (String, String) {
        let answer = self.asks("tools/call", json!({"name": tool, "arguments": arguments}));
        let result = &answer["result"];
        assert_eq!(result["isError"], true, "{tool}: {answer}");
        let said = result["content"][0]["text"].as_str().unwrap();
        let said: Value = serde_json::from_str(said).unwrap();
        let word = |name: &str| said[name].as_str().unwrap().to_owned();
        (word("code"), word("message"))
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn names(tools: &[Value]) -> Vec<&str> {
    (tools.iter())
        .map(|tool| tool["name"].as_str().unwrap())
        .collect()
}

#[test]
fn an_agent_started_as_the_docs_say_has_the_tools() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let docs = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/setup-with-an-agent.md"
    );
    let docs = std::fs::read_to_string(docs).unwrap();
    for agent in ["claude mcp add ", "codex mcp add "] {
        let line = (docs.lines())
            .find(|line| line.starts_with(agent) && line.contains(" brain -- "))
            .unwrap_or_else(|| panic!("no line for {agent}"));
        let (_, started) = line.split_once(" -- ").unwrap();
        let started: Vec<&str> = started.split(' ').collect();
        assert_eq!(started[0], "brain");
        let mut agent = Agent::starts(&home, &started[1..]);
        assert_eq!(names(&agent.lists()), TOOLS);
        // It ends when its agent does.
        drop(agent.to.take());
        assert!(agent.child.wait().unwrap().success());
    }
}

/// Each answers and refuses as the command line does.
#[test]
fn an_agent_searches_reads_and_writes() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let mut agent = Agent::at(&home);

    let tools = agent.lists();
    let search = &tools[0]["inputSchema"]["properties"];
    assert_eq!(
        search["collection"]["enum"],
        json!(["evidence", "knowledge", "projects", "self"])
    );
    holds(&search["kind"]["enum"].to_string(), &["topic", "user-note"]);
    holds(
        &tools[2]["inputSchema"]["properties"]["type"]["enum"].to_string(),
        &["person"],
    );
    for tool in &tools {
        let name = tool["name"].as_str().unwrap();
        let reads = [
            "brain_search",
            "brain_show",
            "brain_entity",
            "brain_read_source",
            "brain_map",
            "brain_ask",
        ];
        let is_read = reads.contains(&name) || name == "brain_page_history";
        assert_eq!(tool["annotations"]["readOnlyHint"], is_read, "{name}");
    }

    let slugs = |found: &Value, list: &str| -> Vec<String> {
        (found[list].as_array().unwrap().iter())
            .map(|page| page["slug"].as_str().unwrap().to_owned())
            .collect()
    };
    let found = agent.calls("brain_search", json!({"query": "hull shape"}));
    let same = home.json(&["search", "hull shape"]);
    assert_eq!(found["has_match"], true, "{found}");
    assert_eq!(found["results"][0]["id"], "hull");
    let same: Vec<_> = (same["found"].as_array().unwrap().iter())
        .map(|found| found["page"]["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs(&found, "results"), same);
    let one = agent.calls("brain_search", json!({"query": "boats", "limit": 1}));
    assert_eq!(slugs(&one, "results").len(), 1);
    assert_eq!(one["truncated"], true);
    let none = agent.calls("brain_search", json!({"query": "zeppelin"}));
    assert_eq!(none["has_match"], false);
    holds(none["message"].as_str().unwrap(), &["Nothing matches"]);
    let (_, said) = agent.refused("brain_search", json!({"query": "x", "colection": "self"}));
    holds(&said, &["colection"]);

    let hull = agent.calls("brain_show", json!({"slug": "hull"}));
    let same = home.json(&["show", "hull"]);
    assert_eq!(hull["content"], same["text"]);
    assert_eq!(hull["version"], same["version"]);
    assert_eq!(hull["truncated"], false);
    let around = |page: &Value| -> Vec<(String, String)> {
        let word = |of: &Value, name: &str| of[name].as_str().unwrap().to_owned();
        (page["related"].as_array().unwrap().iter())
            .map(|of| (word(of, "relation"), word(of, "slug")))
            .collect()
    };
    let is = |relation: &str, slug: &str| (relation.to_owned(), slug.to_owned());
    assert_eq!(around(&hull), [is("links_to", "boats")]);
    let ada = agent.calls("brain_show", json!({"slug": "ada"}));
    assert_eq!(
        around(&ada),
        [
            is("part_of", "yard"),
            is("subject_of", "new-way"),
            is("links_to", "boats"),
            is("linked_from", "new-way")
        ]
    );
    let old = agent.calls("brain_show", json!({"slug": "old-way"}));
    assert_eq!(old["superseded_by"], json!(["new-way"]));
    holds(old["notice"].as_str().unwrap(), &["[[new-way]]"]);
    let (code, said) = agent.refused("brain_show", json!({"slug": "nowhere"}));
    assert_eq!(code, "unknown_page");
    holds(&said, &["nowhere"]);
    assert_eq!(home.run(&["show", "nowhere"]).2, 1);

    let ada = agent.calls("brain_entity", json!({"name": "the helm"}));
    assert_eq!(slugs(&ada, "entities"), ["ada"]);
    assert_eq!(slugs(&ada, "linked_from"), ["new-way"]);
    let shared = agent.calls("brain_entity", json!({"name": "Ada L"}));
    assert_eq!(shared["ambiguous"], true);
    let people = agent.calls("brain_entity", json!({"type": "person"}));
    assert!(slugs(&people, "entities").contains(&"ada".into()));
    let map = agent.calls("brain_map", json!({"facet": "water"}));
    assert_eq!(map["facets"], json!(["craft", "water"]));
    assert_eq!(slugs(&map, "topics"), ["boats", "project-raft"]);

    let text = format!("{NOTE}\nScrub the planks.\n");
    let write = |guard: Value, text: &str| {
        let mut asked = json!({"path": CARE, "content": text, "message": "Boat care"});
        asked
            .as_object_mut()
            .unwrap()
            .extend(guard.as_object().unwrap().clone());
        asked
    };
    let (code, said) = agent.refused("brain_write_page", write(json!({}), &text));
    assert_eq!(code, "unknown_page");
    holds(&said, &["as new"]);
    let made = agent.calls("brain_write_page", write(json!({"new": true}), &text));
    assert_eq!(made["path"], CARE);
    assert_eq!(made["revision"], home.git(&["rev-parse", "HEAD"]).trim());
    assert_eq!(home.git(&["show", &format!("HEAD:{CARE}")]), text);
    let found = agent.calls("brain_search", json!({"query": "scrub planks"}));
    assert_eq!(found["results"][0]["path"], CARE);

    let edit = |old: &str, new: &str| {
        json!({"slug": "boat-care", "message": "When",
            "edits": [{"old_text": old, "new_text": new}]})
    };
    let edited = agent.calls("brain_edit_page", edit("planks.", "planks in spring."));
    assert_eq!(edited["committed"], true);
    let before = home.git(&["rev-parse", "HEAD"]);
    agent.refused("brain_edit_page", edit("no such words", "x"));
    let more = format!("{text}More.\n");
    for old in [&made["version"], &made["revision"]] {
        let (code, said) = agent.refused("brain_write_page", write(json!({"base": old}), &more));
        assert_eq!(code, "page_changed");
        holds(&said, &["whole"]);
        assert!(
            !said.contains(edited["version"].as_str().unwrap()),
            "{said}"
        );
    }
    let (code, said) = agent.refused("brain_write_page", write(json!({}), &more));
    assert_eq!(code, "base_required");
    assert!(
        !said.contains(edited["version"].as_str().unwrap()),
        "{said}"
    );
    for both in [
        json!({"new": true, "replace": true}),
        json!({"base": "", "replace": true}),
    ] {
        let (code, _) = agent.refused("brain_write_page", write(both, &more));
        assert_eq!(code, "bad_request");
    }
    let broken = format!("{more}[[nowhere-at-all]]\n");
    let (code, said) = agent.refused("brain_write_page", write(json!({"replace": true}), &broken));
    assert_eq!(code, "check_refused");
    holds(&said, &["nowhere-at-all"]);
    assert_eq!(home.git(&["rev-parse", "HEAD"]), before);
    assert_eq!(home.git(&["status", "--porcelain"]), "");

    // Its history undoes a change, from the commit that history names.
    let history = agent.calls("brain_page_history", json!({"slug": "boat-care"}));
    let commits = history["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0]["revision"], edited["revision"]);
    let first = json!({"slug": "boat-care", "revision": commits[1]["revision"]});
    let first = agent.calls("brain_show", first);
    assert_eq!(first["content"], text);
    let from = json!({"base": commits[0]["revision"]});
    let undone = agent.calls("brain_write_page", write(from, &text));
    assert_eq!(undone["version"], made["version"]);
    let again = agent.calls("brain_write_page", write(json!({"replace": true}), &text));
    assert_eq!(again["committed"], false);
}

#[test]
fn a_section_is_read_alone_by_the_name_a_search_gave_it() {
    let home = in_git(GOOD);
    let long = "Ä line of it.\n".repeat(8000);
    let text = format!(
        "{NOTE}\n## At night\n\nTwo hands stand the dog watch.\n\n## Long\n\n{long}\n## Twice\n\n## Twice\n"
    );
    home.write("knowledge/boats/watch.md", &text);
    home.commit_at("2031-02-03T12:00:00Z", "Of the watch");
    let _serving = home.serve();
    let mut agent = Agent::at(&home);
    let found = agent.calls("brain_search", json!({"query": "dog watch"}));
    let found = &found["results"][0];
    assert_eq!(
        (&found["section"], &found["changed_on"]),
        (&json!("At night"), &json!("2031-02-03"))
    );

    let mut show = |more: Value| {
        let mut asked = json!({"slug": "watch"});
        (asked.as_object_mut().unwrap()).extend(more.as_object().unwrap().clone());
        agent.calls("brain_show", asked)
    };
    let of = text.chars().count();
    let at = |part: &str| text[..text.find(part).unwrap()].chars().count();
    let night = show(json!({"section": found["section"]}));
    let is = "## At night\n\nTwo hands stand the dog watch.\n\n";
    assert_eq!(night["content"], is);
    assert_eq!(
        night["section"],
        json!({"name": "At night", "offset": at("## At night"), "characters": is.len(), "of": of})
    );
    assert_eq!(night["truncated"], false);
    assert!(night.get("version").is_none(), "{night}");
    let mark = night["part_of"].clone();
    assert!(mark.is_string(), "{night}");
    // One too long for an answer goes on in the page.
    let cut = show(json!({"section": "Long"}));
    assert_eq!(cut["truncated"], true);
    let on = show(json!({"offset": cut["next_offset"]}));
    let words = |part: &Value| part["content"].as_str().unwrap().to_owned();
    let rest = &text[text.find("## Long").unwrap()..];
    assert_eq!(words(&cut) + &words(&on), rest);
    let then = home.git(&["rev-parse", "HEAD"]);
    let then = show(json!({"section": "At night", "revision": then.trim()}));
    assert_eq!(then["content"], is);

    for (name, why) in [("Twice", "has 2 sections"), ("Noon", "has no section")] {
        let (code, said) = agent.refused("brain_show", json!({"slug": "watch", "section": name}));
        assert_eq!(code, "section_unclear");
        let night = format!("At night  (offset {})", at("## At night"));
        holds(&said, &[why, &night, "Twice  (offset"]);
    }
    // Nothing said of a part writes it back over the whole page.
    let write = json!({
        "path": "knowledge/boats/watch.md", "content": is, "message": "x", "base": mark,
    });
    let (code, said) = agent.refused("brain_write_page", write);
    assert_eq!(code, "bad_request");
    holds(&said, &["part_of", "whole"]);
    let both = json!({"slug": "watch", "section": "Long", "offset": 0});
    assert_eq!(agent.refused("brain_show", both).0, "bad_request");
}

#[test]
fn a_long_page_is_read_in_parts() {
    let home = in_git(GOOD);
    let long = format!("{NOTE}\n{}", "höyläys ".repeat(30_000));
    home.write(CARE, &long);
    let _serving = home.serve();
    let mut agent = Agent::at(&home);
    let mut read = String::new();
    let mut next = Some(0);
    while let Some(offset) = next {
        let part = agent.calls("brain_show", json!({"slug": "boat-care", "offset": offset}));
        read += part["content"].as_str().unwrap();
        next = part["next_offset"].as_u64();
        assert_eq!(part["truncated"], next.is_some());
    }
    assert!(read == long, "the parts are not the page");
}

#[test]
fn what_has_no_place_yet_goes_to_the_inbox() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let mut agent = Agent::at(&home);
    let said = "Oak warps when it dries fast. Keep it \"wet\": see [[not-yet]].";
    let asked = json!({"text": said, "provenance": "a talk\non the dock"});
    let filed = agent.calls("brain_propose_context", asked.clone());
    let path = filed["path"].as_str().unwrap();
    holds(
        path,
        &["knowledge/_inbox/", "-oak-warps-when-it-dries-fast.md"],
    );
    let text = home.git(&["show", &format!("HEAD:{path}")]);
    holds(
        &text,
        &[
            "# Oak warps when it dries fast.\n",
            said,
            "a talk on the dock",
        ],
    );
    let found = agent.calls("brain_search", json!({"query": "oak warps dries"}));
    assert_eq!(found["results"][0]["path"], path);
    // The same again is the same note, and another of that name its own.
    let again = agent.calls("brain_propose_context", asked);
    assert_eq!(
        (&again["path"], &again["committed"]),
        (&filed["path"], &json!(false))
    );
    let other = json!({"text": "Oak warps when it dries fast. Ash does not."});
    let other = agent.calls("brain_propose_context", other);
    assert_eq!(other["path"], path.replace(".md", "-2.md"));

    let gap = json!({"subject": "Ropes", "question": "Which rope?", "missing": "Any price."});
    let gap = agent.calls("brain_record_context_gap", gap);
    let text = home.git(&["show", &format!("HEAD:{}", gap["path"].as_str().unwrap())]);
    holds(&text, &["# Gap: Ropes\n", "Which rope?", "Any price."]);

    let log = format!("Day one.\n~~~\n{}", "Höyry and wind. ".repeat(200));
    let asked = json!({"title": "The log", "text": log, "filename": "log.txt",
        "subject": "Boats", "provenance": "the yard"});
    let stored = agent.calls("brain_ingest_source", asked.clone());
    let path = stored["path"].as_str().unwrap().to_owned();
    let slug = path.rsplit('/').next().unwrap().trim_end_matches(".md");
    let mut read = String::new();
    let mut next = Some(0);
    while let Some(offset) = next {
        let part = json!({"slug": slug, "offset": offset, "limit": 1000});
        let part = agent.calls("brain_read_source", part);
        assert_eq!(
            (&part["status"], &part["media"]),
            (&json!("ok"), &json!("txt"))
        );
        assert_eq!(part["sha256"], stored["sha256"]);
        read += part["content"].as_str().unwrap();
        next = part["next_offset"].as_u64();
    }
    assert_eq!(read, log);
    let again = agent.calls("brain_ingest_source", asked);
    assert_eq!(
        (&again["path"], &again["committed"]),
        (&stored["path"], &json!(false))
    );
    // A text that holds a key is kept, and not given back.
    let secret = json!({"title": "Keys", "text": "password = \"hunter2hunter2\"\n"});
    let secret = agent.calls("brain_ingest_source", secret);
    let slug = secret["path"].as_str().unwrap().rsplit('/').next().unwrap();
    let read = agent.calls(
        "brain_read_source",
        json!({"slug": slug.trim_end_matches(".md")}),
    );
    assert_eq!(
        (&read["status"], &read["content"]),
        (&json!("secret"), &json!(""))
    );
    assert!(!home.git(&["grep", "-h", "", "HEAD"]).contains("hunter2"));
    let (code, _) = agent.refused("brain_read_source", json!({"slug": "hull"}));
    assert_eq!(code, "no_source");
    assert_eq!(home.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_brain_with_no_inbox_says_where_to_write_instead() {
    let home = in_git(GOOD);
    home.write(
        "brain.toml",
        &POLICY.replace("inbox = \"knowledge/_inbox\"\n", ""),
    );
    home.git(&["commit", "-qam", "no inbox"]);
    let before = home.git(&["rev-parse", "HEAD"]);
    let _serving = home.serve();
    let mut agent = Agent::at(&home);
    for (tool, asked) in [
        ("brain_propose_context", json!({"text": "x"})),
        ("brain_ingest_source", json!({"title": "x", "text": "x"})),
    ] {
        let (code, said) = agent.refused(tool, asked);
        assert_eq!(code, "no_inbox");
        holds(&said, &["where it belongs"]);
    }
    assert_eq!(home.git(&["rev-parse", "HEAD"]), before);
    let sources = home.config().join("data/sources");
    let kept = std::fs::read_dir(sources).map_or(0, Iterator::count);
    assert_eq!(kept, 0, "a refused source was stored");
}

fn listens(home: &Home) -> String {
    let at = std::fs::read_to_string(home.config().join("data/listen")).unwrap();
    at.trim().to_owned()
}

#[test]
fn an_agent_on_another_machine_has_them_and_waits_out_a_restart() {
    let home = in_git(GOOD);
    let serving = home.serve();
    let away = home.away();
    let mut agent = Agent::at(&away);
    let hull = agent.calls("brain_show", json!({"slug": "hull"}));
    assert_eq!(hull["version"], home.json(&["show", "hull"])["version"]);
    assert!(!Path::exists(&away.config().join("data")));

    let mut here = Agent::at(&home);
    drop(serving);
    for agent in [&mut agent, &mut here] {
        let answer = agent.asks("tools/list", json!({}));
        let said = answer["error"]["message"].as_str().unwrap();
        holds(said, &["Ahjo Brain"]);
    }
    let _serving = home.serve();
    assert_eq!(names(&here.lists()), TOOLS);
}

/// One message to the tools as Swarm forwards it: a POST on its own, with no
/// `initialize` before it. Its status and its answer.
fn posts(at: &str, host: &str, more: &str, method: &str, params: Value) -> (u16, Value) {
    posts_to("agent", at, host, more, method, params)
}

/// The same to the tools at `/mcp/<set>`.
fn posts_to(
    set: &str,
    at: &str,
    host: &str,
    more: &str,
    method: &str,
    params: Value,
) -> (u16, Value) {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
    let mut stream = TcpStream::connect(at).unwrap();
    write!(
        stream,
        "POST /mcp/{set} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\n\
         Accept: application/json\r\n{more}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut said = String::new();
    stream.read_to_string(&mut said).unwrap();
    let (head, body) = said.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

#[test]
fn swarm_forwards_them_and_only_a_named_host_reaches_them_from_outside() {
    let home = in_git(GOOD);
    let closed = home.serve();
    let at = listens(&home);
    let (_, listed) = posts(&at, &at, "", "tools/list", json!({}));
    assert_eq!(names(listed["result"]["tools"].as_array().unwrap()), TOOLS);
    let call = json!({"name": "brain_show", "arguments": {"slug": "hull"}});
    let (_, shown) = posts(&at, &at, "", "tools/call", call);
    let shown = shown["result"]["content"][0]["text"].as_str().unwrap();
    holds(shown, &["A hull's shape"]);

    let away = "rig.tail1.ts.net";
    let status =
        |at: &str, host: &str, more: &str| posts(at, host, more, "tools/list", json!({})).0;
    let elsewhere = "Origin: https://evil.example\r\n";
    assert_eq!(status(&at, away, ""), 403);
    assert_eq!(status(&at, &at, elsewhere), 403);

    drop(closed);
    let file = home.file();
    let text = std::fs::read_to_string(&file).unwrap();
    let open = text.replace("[brain]", &format!("hosts = [\"{away}\"]\n[brain]"));
    std::fs::write(&file, open).unwrap();
    let _open = home.serve();
    let at = listens(&home);
    assert_eq!(status(&at, away, ""), 200);
    assert_eq!(status(&at, away, elsewhere), 403);
    assert_eq!(status(&at, "other.tail1.ts.net", ""), 403);
}

/// A chat reads the start of a long page and short results, and is told what
/// gives the rest. Neither a part nor the refusal of a write tells it the
/// page's version, with which it could write the part back over the whole page
/// (ahjo-k1dq.14).
#[test]
fn a_chat_gets_a_summary_and_is_told_what_gives_the_rest() {
    let home = in_git(GOOD);
    let long = format!("{NOTE}\n[[hull]]\n{}", "höyläys ".repeat(2_000));
    home.write(CARE, &long);
    home.git(&["add", "-A"]);
    home.git(&["commit", "-q", "-m", "long"]);
    let _serving = home.serve();
    let mut agent = Agent::at(&home);
    let at = listens(&home);
    let sends = |tool: &str, arguments: Value| {
        let call = json!({"name": tool, "arguments": arguments, "_meta": {"ahjo/chat": "Muse"}});
        posts(&at, &at, "", "tools/call", call).1["result"].clone()
    };
    let asks = |tool: &str, arguments: Value| {
        let answer = sends(tool, arguments);
        assert_ne!(answer["isError"], true, "{answer}");
        answer["structuredContent"].clone()
    };
    let refused = |tool: &str, arguments: Value| {
        let answer = sends(tool, arguments);
        assert_eq!(answer["isError"], true, "{answer}");
        answer["content"][0]["text"].as_str().unwrap().to_owned()
    };
    let part = asks("brain_show", json!({"slug": "boat-care"}));
    assert_eq!(part["content"].as_str().unwrap().chars().count(), 6_000);
    assert!(part.get("version").is_none(), "{part}");
    let length = long.chars().count().to_string();
    let said = part["shortened"].as_str().unwrap();
    holds(said, &[&length, "next_offset", "full", "part_of"]);

    let version = agent.calls("brain_show", json!({"slug": "boat-care"}))["version"].clone();
    let version = version.as_str().unwrap();
    let write = |guard: Value| {
        let mut asked = json!({"path": CARE, "content": part["content"], "message": "a part"});
        let guard = guard.as_object().unwrap().clone();
        asked.as_object_mut().unwrap().extend(guard);
        refused("brain_write_page", asked)
    };
    let mark = part["part_of"].as_str().unwrap();
    assert!(!mark.contains(version), "{mark}");
    for (guard, code, way) in [
        (json!({}), "base_required", "full"),
        (json!({"new": true}), "page_exists", "full"),
        (json!({"base": "0123456789ab"}), "page_changed", "full"),
        (json!({"base": mark}), "bad_request", "whole"),
    ] {
        let said = write(guard);
        holds(&said, &[code, way]);
        assert!(!said.contains(version), "{code}: {said}");
    }
    let kept = std::fs::read_to_string(home.pages().join(CARE)).unwrap();
    assert!(kept == long, "the page was written over");
    let next = json!({"slug": "boat-care", "offset": part["next_offset"], "limit": 100_000});
    let rest = asks("brain_show", next);
    let read = [&part, &rest].map(|part| part["content"].as_str().unwrap());
    assert!(read.concat() == long, "the parts are not the page");
    assert_eq!(rest["part_of"], part["part_of"]);
    assert_ne!(part["related"], json!([]), "{part}");
    assert_eq!(rest["related"], json!([]), "a later part is text: {rest}");
    let past = refused(
        "brain_show",
        json!({"slug": "boat-care", "offset": long.chars().count()}),
    );
    holds(&past, &["nothing more", &length]);
    let mut whole = asks("brain_show", json!({"slug": "boat-care", "full": true}));
    assert_eq!(
        whole,
        agent.calls("brain_show", json!({"slug": "boat-care"}))
    );
    whole = asks("brain_show", json!({"slug": "hull"}));
    assert!(
        whole["version"].is_string(),
        "a short page is whole: {whole}"
    );
    assert!(whole.get("shortened").is_none(), "{whole}");

    // The next part of a page changed since says so.
    home.write(CARE, &format!("{long}More.\n"));
    let next = json!({"slug": "boat-care", "offset": part["next_offset"]});
    assert_ne!(asks("brain_show", next)["part_of"], part["part_of"]);
    // A revision neither gives a version nor changes, so its parts say neither.
    let first = home.git(&["log", "--format=%H", "-1", "--", CARE]);
    let old = json!({"slug": "boat-care", "revision": first.trim()});
    let old = asks("brain_show", old);
    let said = old["shortened"].as_str().unwrap();
    holds(said, &["next_offset", "full without offset"]);
    assert!(
        !said.contains("version") && !said.contains("changed"),
        "{said}"
    );
    // Full stops at 100,000 characters, a limit at 200,000, and what is said
    // to give the rest does.
    let said = |length: usize, asked: Value| {
        home.write(CARE, &format!("{NOTE}{}", "y".repeat(length - NOTE.len())));
        let read = asks("brain_show", asked);
        assert!(read.get("version").is_none(), "{length}");
        read["shortened"].as_str().unwrap().to_owned()
    };
    let full = json!({"slug": "boat-care", "full": true});
    holds(
        &said(150_000, full.clone()),
        &["limit 150000 without offset"],
    );
    let whole_by = json!({"slug": "boat-care", "limit": 150_000});
    assert!(asks("brain_show", whole_by)["version"].is_string());
    let told = said(250_000, full);
    holds(&told, &["next_offset as offset", "too long to give whole"]);

    // A code block is given whole in the next part, and one longer than a part
    // is said to be cut; the parts are the page.
    let code = |lines: usize| format!("```sh\n{}```\n", "echo oak\n".repeat(lines));
    let coded = format!(
        "{NOTE}\n{}\n{}\n{}",
        "Tar. ".repeat(1_150),
        code(100),
        code(1_000)
    );
    home.write(CARE, &coded);
    let (mut read, mut cut, mut next) = (String::new(), Vec::new(), json!(0));
    while !next.is_null() {
        let part = asks("brain_show", json!({"slug": "boat-care", "offset": next}));
        read.push_str(part["content"].as_str().unwrap());
        cut.push(
            part["shortened"]
                .to_string()
                .contains("inside a code block"),
        );
        let is_open = read.lines().filter(|line| line.starts_with("```")).count() % 2 == 1;
        let ends = part["shortened"]
            .to_string()
            .contains("ends inside a code block");
        assert_eq!(is_open, ends, "{}", part["shortened"]);
        next = part["next_offset"].clone();
    }
    assert!(read == coded, "the parts are not the page");
    assert_eq!(cut, [false, false, true, true]);

    let query = json!({"query": "boats"});
    let every = agent.calls("brain_search", query.clone());
    assert_eq!(
        asks("brain_search", json!({"query": "boats", "full": true})),
        every
    );
    let slugs = |found: &Value| -> Vec<String> {
        let results = found["results"].as_array().unwrap().iter();
        results
            .map(|found| found["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let short = asks("brain_search", json!({"query": "boats", "limit": 1}));
    assert!(short["results"][0].get("path").is_none(), "{short}");
    assert!(short["results"][0]["changed_on"].is_string(), "{short}");
    holds(
        short["shortened"].as_str().unwrap(),
        &["cursor", "limit", "full", "expires"],
    );
    let next = json!({"query": "boats", "limit": 49, "cursor": short["next_cursor"]});
    let rest = asks("brain_search", next);
    assert!(rest.get("next_cursor").is_none(), "{rest}");
    let paged = [slugs(&short), slugs(&rest)].concat();
    assert_eq!(paged[..slugs(&every).len()], slugs(&every));

    // A section is a part too, however short.
    home.write(CARE, &format!("{NOTE}\n## Tar\n\nWarm it.\n\n## Oil\n"));
    let tar = asks("brain_show", json!({"slug": "boat-care", "section": "Tar"}));
    assert_eq!(tar["content"], "## Tar\n\nWarm it.\n\n");
    assert!(tar.get("version").is_none(), "{tar}");
    assert!(tar["part_of"].is_string(), "{tar}");
    holds(
        tar["shortened"].as_str().unwrap(),
        &["full without section"],
    );
}

/// A cursor goes on in its own search alone, and what changed before it since
/// is said: a page more or less there moves all that follows (ahjo-rq6w).
#[test]
fn a_cursor_holds_to_its_search_and_says_when_the_results_changed() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let mut agent = Agent::at(&home);
    let first = json!({"query": "oak", "limit": 1, "collection": "all"});
    let first = agent.calls("brain_search", first);
    let cursor = first["next_cursor"].as_str().unwrap().to_owned();
    let next = |more: Value| {
        let mut asked = json!({"query": "oak", "limit": 1, "cursor": cursor});
        for (key, value) in more.as_object().unwrap() {
            asked[key] = value.clone();
        }
        asked
    };
    for other in [json!({"query": "tar"}), json!({"kind": "source"})] {
        let (code, said) = agent.refused("brain_search", next(other));
        assert_eq!(code, "bad_request");
        assert!(said.contains("is of another search"), "{said}");
        assert!(said.contains("search again without a cursor"), "{said}");
    }
    for made_up in ["1", "1.2", "x.1.1", "1.1.1.1"] {
        let (code, said) = agent.refused("brain_search", next(json!({"cursor": made_up})));
        assert_eq!(code, "bad_request");
        assert!(said.contains("is not a cursor"), "{said}");
        assert!(said.contains("search again without a cursor"), "{said}");
    }
    let changed = |answer: &Value| {
        let said = answer["message"].as_str().unwrap_or_default();
        said.contains("has changed since")
    };
    // `collection: all` is no other search than one that names none.
    let second = agent.calls("brain_search", next(json!({})));
    assert_ne!(second["results"][0]["id"], first["results"][0]["id"]);
    assert!(!changed(&second), "{second}");

    // One that comes first now moves the first result to the second page.
    let text = format!(
        "{}\n\nOak oak oak.\n",
        NOTE.replacen("title: ", "title: Oak, ", 1)
    );
    let made = json!({"path": "knowledge/boats/oak.md", "content": text, "message": "Oak.",
        "new": true});
    agent.calls("brain_write_page", made);
    let now = agent.calls("brain_search", json!({"query": "oak", "limit": 1}));
    assert_ne!(now["results"][0]["id"], first["results"][0]["id"], "{now}");
    let second = agent.calls("brain_search", next(json!({})));
    assert!(changed(&second), "{second}");
    let fresh = json!({"query": "oak", "limit": 1, "cursor": now["next_cursor"]});
    let second = agent.calls("brain_search", fresh);
    assert!(!changed(&second), "{second}");
}

/// SECURITY.md: Swarm says which chat a call is for, and a write has its name.
#[test]
fn what_swarm_passes_on_for_a_chat_has_the_chats_name_in_the_history() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let at = listens(&home);
    let writes = |slug: &str, meta: Value| {
        let path = format!("knowledge/boats/{slug}.md");
        let arguments = json!({"path": path, "content": NOTE, "message": "a note", "new": true});
        let call = json!({"name": "brain_write_page", "arguments": arguments, "_meta": meta});
        let (_, wrote) = posts(&at, &at, "", "tools/call", call);
        assert_ne!(wrote["result"]["isError"], true, "{wrote}");
        home.git(&["log", "-1", "--format=%s"]).trim().to_owned()
    };
    assert_eq!(
        writes("one", json!({"ahjo/chat": "ChatGPT"})),
        "a note (ChatGPT)"
    );
    assert_eq!(writes("two", json!({})), "a note");
    let two_lines = json!({"ahjo/chat": "ChatGPT\nCo-Authored-By: x"});
    assert_eq!(writes("three", two_lines), "a note");
    let idea = json!({"text": "Tar the ropes."});
    let call =
        json!({"name": "brain_propose_context", "arguments": idea, "_meta": {"ahjo/chat": "Muse"}});
    posts(&at, &at, "", "tools/call", call);
    holds(&home.git(&["log", "-1", "--format=%s"]), &["(Muse)"]);
}

/// A key to retry a change with is no argument of a tool that reads: brain_ask
/// has a `key` of its own, and ran without one when given the other.
#[test]
fn a_tool_that_reads_refuses_the_key_of_a_change() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let mut agent = Agent::at(&home);
    for (tool, asked, accepted) in [
        (
            "brain_ask",
            json!({"question": "Why oak?"}),
            "question, key",
        ),
        (
            "ask_context",
            json!({"question": "Why oak?"}),
            "question, key",
        ),
        ("brain_map", json!({}), "facet"),
    ] {
        let mut asked = asked;
        asked["idempotency_key"] = "one".into();
        let (code, said) = agent.refused(tool, asked);
        assert_eq!(code, "invalid_argument", "{tool}: {said}");
        let why = format!("unknown arguments: idempotency_key; accepted fields: {accepted}");
        assert_eq!(said, why, "{tool}");
    }
    // A change takes it.
    let note = json!({"text": "Tar the ropes.", "idempotency_key": "one"});
    let filed = agent.calls("brain_propose_context", note.clone());
    assert_eq!(agent.calls("brain_propose_context", note), filed);
}

/// An edit says all it does: a word in it that means nothing here, such as one
/// for every place, is refused and the page stays as it was.
#[test]
fn an_unknown_field_within_an_argument_is_refused() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let mut agent = Agent::at(&home);
    let slug = agent.calls("brain_search", json!({"query": "oak"}))["results"][0]["id"].clone();
    let page = agent.calls("brain_show", json!({"slug": slug}));
    let word = page["content"].as_str().unwrap().split_whitespace().last();
    let edit = json!({"slug": slug, "message": "Try.",
        "edits": [{"old_text": word, "new_text": "Tar", "all": true}]});
    let (code, said) = agent.refused("brain_edit_page", edit);
    assert_eq!(code, "invalid_argument", "{said}");
    let place = "unknown arguments: edits.0.all; accepted fields in edits.0: old_text, new_text";
    assert_eq!(said, place);
    assert_eq!(agent.calls("brain_show", json!({"slug": slug})), page);
}

/// A client keeps the list it read last. An argument that no tool takes is
/// refused by the tool itself, so the same refusal is of the same tool.
#[test]
fn every_old_name_answers_and_none_is_listed() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let at = listens(&home);
    let mut agent = Agent::at(&home);
    let http = |method: &str, params| posts(&at, &at, "", method, params).1;
    for (old, new) in OLD.into_iter().zip(TOOLS) {
        let stray = |name: &str| json!({"name": name, "arguments": {"stray": 1}});
        let refused = http("tools/call", stray(new));
        assert_eq!(refused["result"]["isError"], true, "{new}: {refused}");
        assert_eq!(http("tools/call", stray(old)), refused, "{old}");
        let refused = agent.refused(new, json!({"stray": 1}));
        assert_eq!(agent.refused(old, json!({"stray": 1})), refused, "{old}");
    }
    let hull = agent.calls("show", json!({"slug": "hull"}));
    assert_eq!(hull, agent.calls("brain_show", json!({"slug": "hull"})));

    // A node that forwards the tools asks for the old names.
    let listed = http("tools/list", json!({}));
    assert_eq!(names(listed["result"]["tools"].as_array().unwrap()), TOOLS);
    assert!(listed["result"].get("_meta").is_none(), "{listed}");
    let asked = http("tools/list", json!({"_meta": {"ahjo/renamed": true}}));
    let was: serde_json::Map<String, Value> = (OLD.into_iter().zip(TOOLS))
        .map(|(old, new)| (old.to_owned(), new.into()))
        .collect();
    assert_eq!(asked["result"]["_meta"]["ahjo/renamed"], Value::from(was));
}

#[test]
fn an_agent_that_may_only_read_is_offered_and_allowed_nothing_that_writes() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let at = listens(&home);
    let ask = |method, params| posts_to("read", &at, &at, "", method, params).1;
    let listed = ask("tools/list", json!({}));
    let reading = [
        "brain_search",
        "brain_show",
        "brain_entity",
        "brain_read_source",
        "brain_map",
        "brain_page_history",
    ];
    let tools = names(listed["result"]["tools"].as_array().unwrap());
    assert_eq!(tools, reading);
    let write =
        json!({"path": "knowledge/boats/new.md", "content": "# New", "new": true, "message": "x"});
    let refused = ask(
        "tools/call",
        json!({"name": "brain_write_page", "arguments": write}),
    );
    assert!(
        refused["error"].is_object() || refused["result"]["isError"] == true,
        "{refused}"
    );
    assert!(!home.pages().join("knowledge/boats/new.md").exists());
}
