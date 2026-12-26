//! Chats outside this machine: the door they have, what each may do there,
//! and what is kept of it.

use std::io::{Read, Write};
use std::net::TcpStream;

use serde_json::{Value, json};

use super::agent::{OLD, TOOLS};
use super::corpus::GOOD;
use super::{Home, Instant, NOTE, PATIENCE, Serving, holds, in_git};

const READS: [&str; 6] = [
    "brain_search",
    "brain_show",
    "brain_entity",
    "brain_read_source",
    "brain_map",
    "brain_page_history",
];
const WRITES: [&str; 5] = [
    "brain_edit_page",
    "brain_write_page",
    "brain_propose_context",
    "brain_record_context_gap",
    "brain_ingest_source",
];
/// Words that no line of the record or of the server's own may have.
const PRIVATE: &str = "marzipan-lighthouse";

/// A brain whose file opens the door, on a port of its own.
fn with_door(home: Home) -> Home {
    let file = home.file();
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replace("[brain]", "connectors = \"127.0.0.1:0\"\n[brain]");
    std::fs::write(&file, text).unwrap();
    home
}

/// Where its chats are answered.
fn door(home: &Home) -> String {
    let listed = home.json(&["connector", "list"]);
    let url = listed["url"].as_str().unwrap();
    let at = url.strip_prefix("http://").unwrap();
    at.strip_suffix("/mcp").unwrap().to_owned()
}

/// Makes a connector and gives its token.
fn add(home: &Home, name: &str, may: &str) -> String {
    let added = home.json(&["connector", "add", name, "--may", may]);
    added["token"].as_str().unwrap().to_owned()
}

fn record(home: &Home) -> String {
    std::fs::read_to_string(home.config().join("data/connector-calls.jsonl")).unwrap()
}

/// The calls in the record that ended, oldest first.
fn calls(home: &Home) -> Vec<Value> {
    (record(home).lines())
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["tool"].is_string() && line["outcome"] != "began")
        .collect()
}

/// One request as written: its status and all of the answer.
fn sends(at: &str, first: &str, headers: &str, body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(at).unwrap();
    write!(
        stream,
        "{first} HTTP/1.1\r\nHost: {at}\r\nContent-Type: application/json\r\n\
         Accept: application/json\r\n{headers}Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut said = String::new();
    stream.read_to_string(&mut said).unwrap();
    let status = said.split(' ').nth(1).unwrap().parse().unwrap();
    (status, said)
}

fn bearer(token: &str) -> String {
    format!("Authorization: Bearer {token}\r\n")
}

/// A chat with a token.
struct Chat {
    at: String,
    token: String,
}

impl Chat {
    fn new(home: &Home, name: &str, may: &str) -> Chat {
        Chat {
            token: add(home, name, may),
            at: door(home),
        }
    }

    fn asks(&self, method: &str, params: Value) -> (u16, Value) {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let headers = bearer(&self.token);
        let (status, said) = sends(&self.at, "POST /mcp", &headers, &body.to_string());
        let body = said.split_once("\r\n\r\n").unwrap().1;
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    fn tools(&self) -> Vec<String> {
        let (_, listed) = self.asks("tools/list", json!({}));
        (listed["result"]["tools"].as_array().unwrap().iter())
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// A call's answer, or the code and words of its refusal.
    fn calls(&self, tool: &str, arguments: Value) -> Result<Value, (String, String)> {
        let params = json!({"name": tool, "arguments": arguments});
        let (_, answer) = self.asks("tools/call", params);
        let result = &answer["result"];
        let said = result["content"][0]["text"].as_str();
        let said = said.unwrap_or_else(|| panic!("{tool}: {answer}"));
        let said: Value = serde_json::from_str(said).unwrap();
        let word = |name: &str| said[name].as_str().unwrap().to_owned();
        match result["isError"] == true {
            true => Err((word("code"), word("message"))),
            false => Ok(said),
        }
    }
}

/// The old name of a tool.
fn was(tool: &str) -> &'static str {
    OLD[TOOLS.iter().position(|now| *now == tool).unwrap()]
}

fn new_page(slug: &str) -> Value {
    json!({"path": format!("knowledge/boats/{slug}.md"), "content": NOTE, "new": true,
        "message": "Add a note"})
}

#[test]
fn the_door_is_closed_until_the_brains_file_opens_it() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let (out, _, code) = home.run(&["connector", "add", "pine", "--may", "read"]);
    assert_eq!(code, 0);
    let file = home.file();
    let how = [
        "answers no chats yet",
        "connectors = \"127.0.0.1:",
        &file.display().to_string(),
    ];
    holds(&out, &how);
    holds(&home.brain(&["connector", "list"]), &how);
    assert_eq!(home.json(&["connector", "list"])["url"], Value::Null);
}

#[test]
fn the_door_answers_the_tools_to_a_token_and_nothing_else() {
    let home = with_door(in_git(GOOD));
    let _serving = home.serve();
    let chat = Chat::new(&home, "pine", "read");
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string();

    // One refusal for every way of having no token that counts.
    let gone = add(&home, "gone", "read");
    home.brain(&["connector", "revoke", "gone"]);
    let mut near = chat.token.clone();
    let last = near.pop().unwrap();
    near.push(if last == '0' { '1' } else { '0' });
    let refused: Vec<(u16, String)> = [
        String::new(),
        bearer(""),
        bearer("wrong"),
        bearer(&near),
        bearer(&gone),
        format!("Authorization: Basic {}\r\n", chat.token),
        format!("Authorization: {}\r\n", chat.token),
        format!("X-Token: {}\r\n", chat.token),
    ]
    .iter()
    .map(|headers| {
        let (status, said) = sends(&chat.at, "POST /mcp", headers, &ping);
        let undated = said.lines().filter(|line| !line.starts_with("date: "));
        (status, undated.collect())
    })
    .collect();
    assert_eq!(refused[0].0, 401);
    assert!(refused.iter().all(|one| one == &refused[0]), "{refused:?}");

    // Nothing else is there, with the token or without.
    let ours = bearer(&chat.token);
    assert_eq!(sends(&chat.at, "POST /mcp", &ours, &ping).0, 200);
    assert_eq!(sends(&chat.at, "GET /mcp", &ours, "").0, 405);
    for path in [
        "GET /",
        "GET /api/health",
        "POST /api/call/page_show",
        "POST /api/call/connector_add",
        "POST /mcp/agent",
        "POST /mcp/read",
        "POST /mcp/pine",
    ] {
        assert_eq!(sends(&chat.at, path, &ours, "{}").0, 404, "{path}");
        assert_eq!(sends(&chat.at, path, "", "{}").0, 404, "{path}");
    }
    let foreign = format!("{ours}Origin: https://evil.example\r\n");
    assert_eq!(sends(&chat.at, "POST /mcp", &foreign, &ping).0, 403);
    let funnel = format!("{ours}Tailscale-Funnel-Request: ?1\r\n");
    assert_eq!(sends(&chat.at, "POST /mcp", &funnel, &ping).0, 403);
    let large = "x".repeat((1 << 20) + 1);
    assert_eq!(sends(&chat.at, "POST /mcp", &ours, &large).0, 413);

    // No connector is made or ended by an agent's own tools either.
    let own = std::fs::read_to_string(home.config().join("data/listen")).unwrap();
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let make = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "connector_add", "arguments": {"name": "sly", "may": ["write"]}}})
    .to_string();
    for path in ["POST /mcp/agent", "POST /mcp"] {
        let (status, said) = sends(own.trim(), path, "", &list);
        assert_eq!(status, 200);
        assert!(!said.contains("\"connector_"), "{said}");
        assert!(!sends(own.trim(), path, "", &make).1.contains("ahjo_brain_"));
    }
    assert!(!home.brain(&["connector", "list"]).contains("sly"));
}

#[test]
fn a_chat_is_offered_and_allowed_only_what_it_was_let() {
    let home = with_door(in_git(GOOD));
    let _serving = home.serve();
    let before = home.git(&["rev-parse", "HEAD"]);
    let ask = ["brain_ask"];
    let all = [&READS[..], &ask, &WRITES].concat();
    for (name, may, has) in [
        ("reader", "read", &READS[..]),
        ("asker", "ask", &ask),
        ("reads-and-asks", "ask,read", &[&READS[..], &ask].concat()),
    ] {
        let chat = Chat::new(&home, name, may);
        let mut offered = chat.tools();
        let mut has: Vec<&str> = has.to_vec();
        offered.sort();
        has.sort();
        assert_eq!(offered, has, "{name}");
        for tool in all.iter().filter(|tool| !has.contains(tool)) {
            for tool in [tool, was(tool)] {
                let params = json!({"name": tool, "arguments": new_page("sneaked")});
                let (_, answer) = chat.asks("tools/call", params);
                assert!(answer["error"].is_object(), "{name} {tool}: {answer}");
            }
        }
        // A tool's old name is let through where the tool is.
        for tool in has {
            let stray = |tool| chat.calls(tool, json!({"stray": 1})).unwrap_err();
            assert_eq!(stray(was(tool)), stray(tool), "{name} {tool}");
        }
    }
    assert_eq!(home.git(&["rev-parse", "HEAD"]), before);

    let writer = Chat::new(&home, "writer", "write");
    let mut offered = writer.tools();
    let mut writes = WRITES.to_vec();
    offered.sort();
    writes.sort_unstable();
    assert_eq!(offered, writes);
    let (_, hello) = writer.asks("initialize", json!({"protocolVersion": "2025-06-18"}));
    let told = hello["result"]["instructions"].as_str().unwrap();
    holds(told, &["you have only", "brain_edit_page"]);
}

#[test]
fn what_a_chat_writes_has_its_name_in_the_history() {
    let home = with_door(in_git(GOOD));
    let _serving = home.serve();
    let chat = Chat::new(&home, "pine", "read,write");
    let subject = || home.git(&["log", "-1", "--format=%s"]).trim().to_owned();

    let made = chat.calls("brain_write_page", new_page("caulk")).unwrap();
    assert_eq!(subject(), "Add a note (pine)");
    assert_eq!(made["revision"], home.git(&["rev-parse", "HEAD"]).trim());
    let edits = json!([{"old_text": "# A note", "new_text": "# A better note"}]);
    let edit = json!({"slug": "caulk", "message": "Name it", "edits": edits});
    chat.calls("brain_edit_page", edit).unwrap();
    assert_eq!(subject(), "Name it (pine)");
    let note = json!({"text": "Tar keeps well in the cold."});
    let filed = chat.calls("brain_propose_context", note).unwrap();
    assert_eq!(subject(), "Inbox: Tar keeps well in the cold. (pine)");
    let page = home.git(&["show", &format!("HEAD:{}", filed["path"].as_str().unwrap())]);
    holds(&page, &["origin: pine\n"]);

    // A chat with a token is who its token says, whatever it says itself.
    let forged = json!({"name": "brain_write_page", "arguments": new_page("oakum"),
        "_meta": {"ahjo/chat": "birch"}});
    chat.asks("tools/call", forged);
    assert_eq!(subject(), "Add a note (pine)");

    // The same change asked for again under its key is not made again.
    let mut asked = new_page("keyed");
    asked["idempotency_key"] = "one-key".into();
    let first = chat.calls("brain_write_page", asked.clone()).unwrap();
    assert_eq!(
        chat.calls("brain_write_page", asked.clone()).unwrap(),
        first
    );
    // Another chat's key is its own.
    asked["content"] = NOTE.replace("# A note", "# Another").into();
    let other = Chat::new(&home, "oak", "write");
    let (code, _) = other.calls("brain_write_page", asked.clone()).unwrap_err();
    assert_eq!(code, "page_exists");
    // Its own, for another change, it is told to leave.
    let (code, said) = chat.calls("brain_write_page", asked).unwrap_err();
    assert_eq!(code, "idempotency_conflict");
    holds(&said, &["use a new key"]);

    // A tool that reads has no such key, and says what it takes.
    let reader = Chat::new(&home, "elm", "read");
    let asked = json!({"slug": "hull", "idempotency_key": "one-key"});
    let (code, said) = reader.calls("brain_show", asked).unwrap_err();
    assert_eq!(code, "invalid_argument");
    holds(&said, &["idempotency_key", "slug", "revision", "offset"]);

    let ended = calls(&home);
    assert_eq!(ended[0]["connector"], "pine");
    assert_eq!(ended[0]["tool"], "brain_write_page");
    assert_eq!(ended[0]["outcome"], "ok");
    assert_eq!(ended[0]["page"], made["path"]);
    assert_eq!(ended[0]["commit"], made["revision"]);
}

#[test]
fn a_revoked_or_ended_token_stops_working_at_once_and_after_a_restart() {
    let home = with_door(in_git(GOOD));
    let serving = home.serve();
    let mut chat = Chat::new(&home, "pine", "read");
    let mut stays = Chat::new(&home, "oak", "read");
    assert_eq!(chat.asks("ping", json!({})).0, 200);
    home.brain(&["connector", "revoke", "pine"]);
    assert_eq!(chat.asks("ping", json!({})).0, 401);
    // Its name stays its own in the history, so nobody else gets it.
    let (_, err, code) = home.run(&["connector", "add", "pine", "--may", "read"]);
    assert_eq!(code, 1);
    holds(&err, &["take another name"]);
    assert_eq!(home.run(&["connector", "revoke", "elm"]).2, 1);
    drop(serving);

    let _serving = home.serve();
    (chat.at, stays.at) = (door(&home), door(&home));
    assert_eq!(chat.asks("ping", json!({})).0, 401);
    assert_eq!(stays.asks("ping", json!({})).0, 200);
    let listed = home.brain(&["connector", "list"]);
    holds(&listed, &["pine  read  revoked ", "oak  read  until "]);

    drop(_serving);
    let file = home.config().join("data/connectors.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut kept: Value = serde_json::from_str(&text).unwrap();
    kept["connectors"][1]["expires"] = "2020-01-01T00:00:00Z".into();
    std::fs::write(&file, kept.to_string()).unwrap();
    let _serving = home.serve();
    stays.at = door(&home);
    assert_eq!(stays.asks("ping", json!({})).0, 401);
    holds(&home.brain(&["connector", "list"]), &["ended 2020-01-01"]);
}

#[test]
fn a_list_that_does_not_read_lets_nobody_in_and_is_not_written_over() {
    let home = with_door(in_git(GOOD));
    let serving = home.serve();
    let mut chat = Chat::new(&home, "pine", "read");
    drop(serving);
    let file = home.config().join("data/connectors.json");
    std::fs::write(&file, "{ half").unwrap();
    let _serving = home.serve();
    // The door's port is new, and no list can tell it: the server's log does.
    let said = std::fs::read_to_string(home.dir.path().join("server-said")).unwrap();
    let door = said.split("have a token on http://").nth(1).unwrap();
    let at = door.lines().next().unwrap().to_owned();
    chat.at = at;
    assert_eq!(chat.asks("ping", json!({})).0, 401);
    let (_, err, code) = home.run(&["connector", "add", "oak", "--may", "read"]);
    assert_eq!(code, 1);
    holds(&err, &["connectors.json does not read"]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ half");
    holds(&home.health()["needs"].to_string(), &["No chat is let in"]);
    // The brain itself goes on.
    holds(&home.brain(&["show", "hull"]), &["hull"]);
}

#[test]
fn a_change_that_cannot_be_recorded_is_not_made() {
    let home = with_door(in_git(GOOD));
    let serving = home.serve();
    let mut chat = Chat::new(&home, "pine", "read,write");
    drop(serving);
    let file = home.config().join("data/connector-calls.jsonl");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let _serving = home.serve();
    chat.at = door(&home);
    let before = home.git(&["rev-parse", "HEAD"]);
    let (code, said) = chat
        .calls("brain_write_page", new_page("lost"))
        .unwrap_err();
    assert_eq!(code, "record_failed");
    holds(&said, &["nothing was done"]);
    assert_eq!(home.git(&["rev-parse", "HEAD"]), before);
    assert!(!home.pages().join("knowledge/boats/lost.md").exists());
}

#[test]
fn neither_tokens_nor_what_was_said_are_kept_or_told_outside() {
    let home = with_door(in_git(GOOD));
    let page = format!("{NOTE}\n{PRIVATE}\n");
    home.write("knowledge/boats/secret.md", &page);
    home.git(&["add", "-A"]);
    home.git(&["commit", "-q", "-m", "secret"]);
    let log = home.dir.path().join("log");
    let mut command = home.command(&["serve"]);
    command.stderr(std::fs::File::create(&log).unwrap());
    let child = command.spawn().unwrap();
    let _serving = Serving(child);
    let started = Instant::now();
    while home.run(&["map"]).2 != 0 {
        assert!(started.elapsed() < PATIENCE, "the server never answered");
    }
    let chat = Chat::new(&home, "pine", "read,write");
    chat.calls("brain_search", json!({"query": PRIVATE}))
        .unwrap();
    chat.calls("brain_show", json!({"slug": "secret"})).unwrap();
    chat.calls("brain_show", json!({"slug": PRIVATE}))
        .unwrap_err();
    let _ = chat.asks("tools/call", json!({"name": PRIVATE, "arguments": {}}));
    let _ = chat.asks(PRIVATE, json!({}));
    let wrong = bearer(PRIVATE);
    assert_eq!(sends(&chat.at, "POST /mcp", &wrong, PRIVATE).0, 401);
    let named = format!("{}User-Agent: {PRIVATE}\r\n", bearer(&chat.token));
    let params = json!({"name": "brain_map", "arguments": {}});
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
    let body = body.to_string();
    assert_eq!(sends(&chat.at, "POST /mcp", &named, &body).0, 200);
    let mut text = new_page("told");
    text["content"] = page.clone().into();
    text["message"] = PRIVATE.into();
    chat.calls("brain_write_page", text).unwrap();

    let kept = std::fs::read_to_string(home.config().join("data/connectors.json")).unwrap();
    let said = std::fs::read_to_string(&log).unwrap();
    for (name, text) in [("record", record(&home)), ("list", kept), ("log", said)] {
        for word in [PRIVATE, &chat.token] {
            assert!(!text.contains(word), "the {name} has {word}:\n{text}");
        }
    }
    holds(&record(&home), &["\"unknown_tool\"", "\"refused\""]);
    #[cfg(unix)]
    for file in ["connectors.json", "connector-calls.jsonl"] {
        use std::os::unix::fs::PermissionsExt;
        let file = home.config().join("data").join(file);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{}", file.display());
    }

    // A refusal that names a folder here does not do so outside.
    std::fs::write(home.pages().join(".git/index.lock"), "").unwrap();
    let asked = new_page("late");
    let (code, said) = chat.calls("brain_write_page", asked).unwrap_err();
    assert_eq!(code, "git_busy");
    let here = home.dir.path().display().to_string();
    for word in [here.as_str(), "lock"] {
        assert!(!said.contains(word), "{said}");
    }
    std::fs::remove_file(home.pages().join(".git/index.lock")).unwrap();
}

/// What is wrong elsewhere in the brain stops a write, and is not the chat's
/// to read.
#[test]
fn a_chat_hears_only_of_its_own_page() {
    let home = with_door(in_git(GOOD));
    let policy = std::fs::read_to_string(home.pages().join("brain.toml")).unwrap_or_default();
    let glossary = format!("/nowhere/{PRIVATE}.md");
    home.write(
        "brain.toml",
        &format!("glossaries = [\"{glossary}\"]\n{policy}"),
    );
    home.git(&["add", "-A"]);
    home.git(&["commit", "-q", "-m", "a glossary"]);
    let _serving = home.serve();
    let chat = Chat::new(&home, "pine", "read,write");
    // What stops nobody's write is not told either.
    let said = chat.calls("brain_write_page", new_page("early")).unwrap();
    assert!(!said.to_string().contains(PRIVATE), "{said}");
    home.write("brain.toml", &format!("{PRIVATE} = 1\n{policy}"));
    let (code, said) = chat
        .calls("brain_write_page", new_page("late"))
        .unwrap_err();
    assert_eq!(code, "check_refused");
    holds(&said, &["nothing was changed", "only the brain's user"]);
    assert!(!said.contains(PRIVATE), "{said}");
}

/// One that may only write learns neither which files are on this machine nor
/// where others' pages are, whatever it writes. One that reads is told, though
/// of no file outside the folders whose links are checked.
#[test]
fn a_chat_that_may_not_read_hears_of_no_file_and_no_other_page() {
    let home = with_door(in_git(GOOD));
    let shared = home.dir.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::write(shared.join("here.md"), "").unwrap();
    let shared = shared.display().to_string();
    let policy = super::corpus::POLICY.replace("\"/srv\", \"/home\"", &format!("'{shared}'"));
    home.write("brain.toml", &policy);
    let twin = NOTE.replace("---\n#", "aliases: [\"the twins\"]\n---\n#");
    home.write("knowledge/crew/castor.md", &twin);
    home.write("knowledge/boats/pollux.md", &twin);
    home.git(&["add", "-A"]);
    home.git(&["commit", "-q", "-m", "twins"]);
    let _serving = home.serve();
    let writer = Chat::new(&home, "pine", "write");
    let reader = Chat::new(&home, "oak", "read,write");
    let log = json!({"title": "The log", "text": "Day one.", "subject": "Boats"});
    let stored = reader.calls("brain_ingest_source", log.clone()).unwrap();

    let page = |path: &str, text: String| json!({"path": path, "content": text, "new": true, "message": "Add"});
    let field = |line: &str| NOTE.replace("---\n#", &format!("{line}\n---\n#"));
    let edit = |name: &str, from: &str, to: &str| {
        let edits = json!([{"old_text": from, "new_text": to}]);
        json!({"slug": name, "message": "Mend", "edits": edits})
    };
    let links = format!("[a]({shared}/here.md) [b]({shared}/lost.md) [c]({shared}/../lost.md)");
    let expired = "\n<!-- expires: 2020-01-01 -->\nOak is cheap";
    let undone = json!({"slug": "Building boats", "message": "Mend", "edits": [
        {"old_text": "Oak is cheap", "new_text": "x y z"},
        {"old_text": "x y z", "new_text": "Oak is cheap"},
    ]});
    // The change, what is still said of it to the writer, and what only the
    // one who reads is told.
    for (tool, asked, both, only) in [
        (
            "brain_write_page",
            page("knowledge/crew/links.md", format!("{NOTE}\n{links}\n")),
            "Created",
            "shared/lost.md, which does not exist",
        ),
        (
            "brain_write_page",
            page(
                "knowledge/crew/lark.md",
                field("entity: person\naliases: [\"Ada Lark\"]"),
            ),
            "Created",
            "as does knowledge/crew/ada.md",
        ),
        (
            "brain_write_page",
            page("knowledge/crew/hull.md", NOTE.into()),
            "duplicate slug hull",
            "knowledge/boats/hull.md",
        ),
        (
            "brain_write_page",
            page("knowledge/crew/link.md", format!("{NOTE}\n[[the twins]]\n")),
            "broken link [[the twins]]",
            "castor",
        ),
        (
            "brain_write_page",
            page(
                "knowledge/crew/about.md",
                field("about: [\"[[the twins]]\"]"),
            ),
            "about [[the twins]] is an alias of 2 pages",
            "castor",
        ),
        (
            "brain_edit_page",
            edit("the twins", "# A note", "# Mended"),
            "is 2 pages",
            "knowledge/crew/castor.md",
        ),
        (
            "brain_edit_page",
            edit("Building boats", "no such words", "x"),
            "the edit was not made",
            "is in knowledge/boats/boats.md 0 times",
        ),
        (
            "brain_edit_page",
            undone,
            "the edit was not made",
            "No change: knowledge/boats/boats.md",
        ),
        (
            "brain_edit_page",
            edit("Building boats", "Oak is cheap", expired),
            "it now: Building boats",
            "knowledge/boats/boats.md",
        ),
        (
            "brain_edit_page",
            edit("Building boats", "Oak is cheap", "[[nowhere]] is cheap"),
            "the edit was not made",
            "broken link [[nowhere]] in knowledge/boats/boats.md",
        ),
        (
            "brain_ingest_source",
            log,
            "No change",
            stored["path"].as_str().unwrap(),
        ),
    ] {
        let told = |chat: &Chat, asked: &Value| match chat.calls(tool, asked.clone()) {
            Ok(said) => said.to_string(),
            Err((_, said)) => said,
        };
        let said = told(&writer, &asked);
        holds(&said, &[both]);
        for word in [
            only,
            "castor",
            "pollux",
            "lost.md",
            "here.md",
            "knowledge/boats",
        ] {
            assert!(!said.contains(word), "{word}: {said}");
        }
        let mut asked = asked;
        if said.contains("Created") {
            // The same page from another chat, over the first.
            asked["new"] = false.into();
            asked["replace"] = true.into();
            asked["content"] = format!("{}\nMore.\n", asked["content"].as_str().unwrap()).into();
        }
        let said = told(&reader, &asked);
        holds(&said, &[only]);
        for word in ["here.md", "../"] {
            assert!(!said.contains(word), "{word}: {said}");
        }
    }
}

/// One that may only write cannot test what a page says: an edit that is not
/// made is answered the same whether its old text is there or not (ahjo-ndl6).
#[test]
fn a_chat_that_may_not_read_hears_the_same_of_every_edit_not_made() {
    let home = with_door(in_git(GOOD));
    let _serving = home.serve();
    let writer = Chat::new(&home, "pine", "write");
    let reader = Chat::new(&home, "oak", "read,write");
    let sent = |chat: &Chat, message: &str, edits: &[(&str, &str)]| {
        let edits: Vec<Value> = (edits.iter())
            .map(|(old, new)| json!({"old_text": old, "new_text": new}))
            .collect();
        let asked = json!({"slug": "Building boats", "message": message, "edits": edits});
        let params = json!({"name": "brain_edit_page", "arguments": asked});
        chat.asks("tools/call", params).1["result"].to_string()
    };
    let answer = |chat: &Chat, edits: &[(&str, &str)]| sent(chat, "Mend", edits);
    let is_there = "Oak is cheap";
    let absent = answer(&writer, &[("no such words", "[[nowhere]]")]);
    holds(&absent, &["the edit was not made"]);
    for (edits, why) in [
        (&[(is_there, "[[nowhere]]")][..], "broken link [[nowhere]]"),
        (&[("kind: topic", "kind: nonsense")], "nonsense"),
        (&[("a", "b")], "exactly once"),
        (&[(is_there, "x y z"), ("x y z", is_there)], "No change"),
        (&[(is_there, "x y z"), ("no such words", "x")], "edit 2"),
    ] {
        assert_eq!(answer(&writer, edits), absent, "{edits:?}");
        holds(&answer(&reader, edits), &[why]);
    }

    // A message Git would refuse, once there is something to commit.
    let long = "long ".repeat(30_000);
    for (message, why) in [("Mend\n\nx\0", "NUL"), (&long, "first line")] {
        let [found, not] = [is_there, "no such words"].map(|old| {
            let edits = [(old, "Oak is dear")];
            sent(&writer, message, &edits)
        });
        holds(&found, &["bad_request", why]);
        assert_eq!(found, not, "{why}");
    }

    // Nor does what stops only the commit tell: Git cannot sign it.
    let page = home.pages().join("knowledge/boats/boats.md");
    let text = std::fs::read_to_string(&page).unwrap();
    home.git(&["config", "commit.gpgSign", "true"]);
    home.git(&["config", "gpg.program", "no-such-program"]);
    let edits = [(is_there, "Oak is dear")];
    holds(&answer(&reader, &edits), &["git_failed"]);
    assert_eq!(answer(&writer, &edits), absent);
    assert_eq!(answer(&writer, &[("no such words", "x")]), absent);
    assert_eq!(std::fs::read_to_string(&page).unwrap(), text);
}

/// An edit by one that may only write waits for a merge before it looks for the
/// old text, and so finds what the merge brought (ahjo-vvs8).
#[test]
fn an_edit_by_a_chat_that_may_not_read_waits_for_a_merge_first() {
    let home = with_door(in_git(GOOD));
    let _serving = home.serve();
    let writer = Chat::new(&home, "pine", "write");
    let reader = Chat::new(&home, "oak", "read,write");
    let edit = |old: &str| {
        json!({"slug": "Building boats", "message": "Mend",
            "edits": [{"old_text": old, "new_text": "Elm is dear"}]})
    };
    let page = "knowledge/boats/boats.md";
    let text = std::fs::read_to_string(home.pages().join(page)).unwrap();
    home.write(".git/MERGE_HEAD", &home.git(&["rev-parse", "HEAD"]));
    let done = std::thread::scope(|all| {
        let waits = all.spawn(|| writer.calls("brain_edit_page", edit("Elm is cheap")));
        // One who may read is answered meanwhile; by then the other has come.
        let (code, _) = (reader.calls("brain_edit_page", edit("no such words"))).unwrap_err();
        assert_eq!(code, "edit_unclear");
        home.write(page, &format!("{text}\nElm is cheap.\n"));
        home.git(&["add", page]);
        home.git(&["commit", "-q", "-m", "merged"]);
        waits.join().unwrap()
    });
    assert!(done.is_ok(), "{done:?}");
}

#[test]
fn a_connector_is_made_only_with_a_good_name_and_something_to_do() {
    let home = with_door(in_git(GOOD));
    let _serving = home.serve();
    let refused = |args: &[&str], word: &str| {
        let (out, err, code) = home.run(&[&["connector"], args].concat());
        assert_ne!(code, 0, "{args:?}: {out}");
        holds(&err, &[word]);
    };
    refused(&[], "usage: brain connector");
    refused(&["add", "pine"], "--may");
    refused(&["add", "pine", "--may", "delete"], "read, ask and write");
    refused(&["add", "Pine Tree", "--may", "read"], "lowercase");
    refused(&["add", "pine", "--may", "read", "--days", "0"], "days");
    refused(&["add", "pine", "--may", "read", "--days", "4000"], "days");
    let out = home.brain(&["connector", "list"]);
    holds(&out, &["No chat outside this machine may use this brain."]);
    let out = home.brain(&["connector", "add", "pine", "--may", "read,ask"]);
    holds(
        &out,
        &["pine may read, ask until ", "ahjo_brain_", "Bearer"],
    );
    assert_eq!(
        home.json(&["connector", "list"])["connectors"][0]["works"],
        true
    );
}

/// Asking spends the user's quota, so one question at a time, and it ends
/// when its chat goes.
#[cfg(unix)]
#[test]
fn one_question_is_answered_at_a_time_and_one_begun_outlives_no_chat() {
    let home = with_door(in_git(GOOD));
    let begun = home.dir.path().join("begun");
    let script = format!("touch '{}'\nstays", begun.display());
    let _serving = super::ask::serve_with(&home, &script, "");
    let chat = Chat::new(&home, "pine", "read,ask");
    let question = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "brain_ask", "arguments": {"question": PRIVATE}}})
    .to_string();
    let mut waits = TcpStream::connect(&chat.at).unwrap();
    write!(
        waits,
        "POST /mcp HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\n\
         Accept: application/json\r\n{}Content-Length: {}\r\n\r\n{question}",
        chat.at,
        bearer(&chat.token),
        question.len()
    )
    .unwrap();
    let started = Instant::now();
    let wait = |done: &dyn Fn() -> bool, what: &str| {
        while !done() {
            assert!(started.elapsed() < PATIENCE, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    wait(&|| begun.exists(), "the agent never began");
    let (code, _) = chat
        .calls("brain_ask", json!({"question": "x"}))
        .unwrap_err();
    assert_eq!(code, "busy");
    chat.calls("brain_show", json!({"slug": "hull"})).unwrap();
    drop(waits);
    wait(
        &|| calls(&home).iter().any(|call| call["outcome"] == "left"),
        "it still works",
    );
    assert!(!record(&home).contains(PRIVATE));
}
