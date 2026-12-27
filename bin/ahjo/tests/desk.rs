//! The Desk in the connectors: a chat finds, reads and answers asks through
//! the node, on a Desk server of the test's own, by the same way a chat's
//! calls go on the user's machine (ahjo-ljqb.2).
#![cfg(unix)]

use std::net::SocketAddr;
use std::process::Command;

use ahjo_desk_contract::{
    Ask, AskAnswer, AskCreate, AskEnd, AskMark, AskShow, Draft, End, MEDIA_PATH, Mark, StoredSave,
};
use ahjo_node_kit::product::{self, Instance};
use ahjo_testkit::{process::Node, tmux::Server};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CHATGPT: &str = "openai-mcp/1.0.0";
const GROK: &str = "grok-connectors-manager/0.1.0";

/// Two desks and one that only who names it is told of.
const DESKS: &str = "[server]\ndata = \"data\"\nlisten = \"127.0.0.1:0\"\n\
    [desk]\nuser = \"Robin\"\n\
    [desk.desks.lamps]\nname = \"Lamps\"\nprefix = \"L\"\n\
    [desk.desks.boats]\nname = \"Boats\"\nprefix = \"B\"\n\
    [desk.desks.den]\nprefix = \"D\"\nunlisted = true\n";

/// Where a test's Desk is installed, in its folder.
const INSTALLED: &str = "installed/desk";

/// A desk server and a node whose connectors forward it.
struct Desk {
    server: product::Server,
    instance: Instance,
    node: Node,
    /// The node's connectors' door.
    door: SocketAddr,
    tmux: Server,
}

impl Desk {
    /// `None` where there is no tmux. `more` is the node's other config.
    async fn start(label: &str, more: &str) -> Option<Desk> {
        Desk::of(label, DESKS, more).await
    }

    /// `desks` is the instance's file, with `@` for the folder the node
    /// shows, which has the folders `pictures` and `backups`. The instance
    /// is installed on the node's machine, its folder among the files shown.
    async fn of(label: &str, desks: &str, more: &str) -> Option<Desk> {
        let tmux = Server::start_in(label)?;
        for folder in [INSTALLED, "pictures", "backups"] {
            std::fs::create_dir_all(tmux.dir().join(folder)).unwrap();
        }
        let file = tmux.dir().join(INSTALLED).join("main.toml");
        let desks = desks.replace('@', tmux.dir().to_str().unwrap());
        std::fs::write(&file, desks).unwrap();
        let instance = Instance::load(product::DESK, &file).unwrap();
        let server = product::serve(&instance, &[ahjo_desk_server::LISTING]).await;
        let server = server.unwrap();
        let bridge = format!("[desk]\nbridge = \"http://{}/mcp/agent\"\n", server.address);
        let node = node_on(&tmux, &(bridge + more));
        Some(Desk {
            server,
            instance,
            door: node.door(),
            node,
            tmux,
        })
    }

    /// Answers `id` as the user does on the desk itself.
    async fn press(&self, id: &str, answer: Value) {
        let mut asked = json!({ "id": id, "desk": "lamps", "round": 1 });
        asked
            .as_object_mut()
            .unwrap()
            .extend(answer.as_object().unwrap().clone());
        let asked: AskAnswer = serde_json::from_value(asked).unwrap();
        self.instance.call(&asked).await.unwrap();
    }

    async fn post(&self, desk: &str, round_of: Option<&str>, ask: Value) -> Ask {
        let mut ask: Draft = serde_json::from_value(ask).unwrap();
        if round_of.is_none() {
            ask.bead = Some("lamps-1".into());
        }
        let asked = AskCreate {
            desk: Some(desk.into()),
            round_of: round_of.map(str::to_owned),
            ask,
        };
        self.instance.call(&asked).await.unwrap().ask
    }

    /// An ask as the desk itself has it.
    async fn kept(&self, desk: &str, id: &str) -> Ask {
        let asked = AskShow {
            desk: Some(desk.into()),
            id: id.into(),
        };
        self.instance.call(&asked).await.unwrap()
    }

    /// What `tool` answers the chat `agent`: its value, or its error's code
    /// and words.
    async fn call(&self, agent: &str, tool: &str, arguments: Value) -> Result<Value, [String; 2]> {
        call(self.door, agent, tool, arguments).await
    }

    async fn read(&self, command: &str, arguments: Value) -> Result<Value, [String; 2]> {
        let relayed = json!({ "command": command, "arguments": arguments });
        self.call(CHATGPT, "command_read", relayed).await
    }

    async fn change(&self, command: &str, arguments: Value) -> Result<Value, [String; 2]> {
        let relayed = json!({ "command": command, "arguments": arguments });
        self.call(CHATGPT, "command_change", relayed).await
    }

    /// Sends the desk a picture, and gives it as a draft names it.
    async fn picture(&self, name: &str) -> Value {
        let bytes = b"\x89PNG\r\n\x1a\nnot much of one";
        let hash: String = (Sha256::digest(bytes).iter())
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let path = format!("{MEDIA_PATH}/{hash}");
        let (status, said) = http(self.server.address, "PUT", &path, "-", bytes).await;
        assert!((200..300).contains(&status), "{status} {said}");
        json!({ "path": format!("/shots/{name}"), "caption": "The lamp by day",
                "files": [{ "name": name, "hash": hash, "size": bytes.len() }] })
    }
}

fn node_on(tmux: &Server, more: &str) -> Node {
    let config = tmux.dir().join("config.toml");
    let written = format!(
        "[terminals]\nsocket = {:?}\n[files]\nroots = [{:?}]\n{more}\
         [node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n",
        tmux.socket_path(),
        tmux.dir()
    );
    std::fs::write(&config, written).unwrap();
    // The home the node is given is made as it starts: the Desk is then
    // installed there through a link.
    let install = "mkdir -p \"$XDG_CONFIG_HOME/ahjo\" \
                   && ln -s \"$INSTALLED\" \"$XDG_CONFIG_HOME/ahjo/desk\" && exec \"$0\" \"$@\"";
    let mut command = Command::new("sh");
    command
        .args(["-c", install, env!("CARGO_BIN_EXE_ahjo")])
        .args(["serve", "--config"])
        .arg(&config)
        .env("INSTALLED", tmux.dir().join(INSTALLED));
    Node::start(&mut command, "127.0.0.1:0".parse().unwrap())
}

async fn http(at: SocketAddr, method: &str, path: &str, agent: &str, body: &[u8]) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(at).await.unwrap();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {at}\r\nContent-Type: application/json\r\n\
         User-Agent: {agent}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let whole = [head.as_bytes(), body].concat();
    stream.write_all(&whole).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_owned())
}

async fn rpc(at: SocketAddr, path: &str, agent: &str, method: &str, params: Value) -> Value {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let (status, said) = http(at, "POST", path, agent, body.to_string().as_bytes()).await;
    assert_eq!(status, 200, "{path}: {said}");
    serde_json::from_str(&said).unwrap()
}

fn outcome(answer: &Value) -> Result<Value, [String; 2]> {
    let result = &answer["result"];
    if result["isError"] == false {
        // Grok is given the text alone, ChatGPT the value alone.
        let text = || result["content"][0]["text"].as_str().unwrap();
        return Ok(match result.get("structuredContent") {
            Some(value) => value.clone(),
            None => serde_json::from_str(text()).unwrap(),
        });
    }
    let said = result["content"][0]["text"].as_str();
    let said: Value = serde_json::from_str(said.unwrap_or_else(|| panic!("{answer}"))).unwrap();
    Err(["code", "message"].map(|field| said[field].as_str().unwrap().to_owned()))
}

async fn call(
    at: SocketAddr,
    agent: &str,
    tool: &str,
    arguments: Value,
) -> Result<Value, [String; 2]> {
    let params = json!({ "name": tool, "arguments": arguments });
    outcome(&rpc(at, "/mcp/assistant", agent, "tools/call", params).await)
}

fn gate() -> Value {
    json!({ "title": "Which gate?", "options": [
        { "name": "Ash", "why": "lighter" }, { "name": "Oak", "why": "lasts" }] })
}

/// A chat finds the Desk by the words people use, sees what waits on every
/// listed desk, and submits the user's answer: recorded as given on that
/// chat, once for a key, and refused for an older round or a changed ask.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_finds_reads_and_answers_an_ask() {
    let Some(desk) = Desk::start("ahjo-desk-chat", "").await else {
        return;
    };
    desk.post("lamps", None, gate()).await;
    desk.post("boats", None, json!({ "title": "Which rope?" }))
        .await;
    desk.post("den", None, json!({ "title": "Which cave?" }))
        .await;

    // Nothing more is listed: the Desk is found.
    let listed = rpc(
        desk.door,
        "/mcp/assistant",
        CHATGPT,
        "tools/list",
        json!({}),
    );
    let listed = listed.await["result"]["tools"].as_array().unwrap().len();
    assert_eq!(listed, ahjo::ASSISTANT.tools.len());
    for (words, first, with) in [
        ("desk answer", "ask_answer", "command_change"),
        ("answer ask", "ask_answer", "command_change"),
        ("list desk asks", "ask_list", "command_read"),
        ("open questions", "ask_list", "command_read"),
        ("what is waiting for me", "ask_list", "command_read"),
    ] {
        let found = desk
            .call(CHATGPT, "command_search", json!({ "query": words }))
            .await;
        let found = found.unwrap()["commands"][0].clone();
        assert_eq!(found["name"], first, "{words}: {found}");
        assert_eq!(found["run_with"], with, "{words}: {found}");
    }

    let waiting = desk.read("ask_list", json!({})).await.unwrap();
    let ids = |found: &Value| -> Vec<String> {
        let asks = found["asks"].as_array().unwrap().iter();
        asks.map(|ask| ask["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids(&waiting), ["B1", "L1"], "{waiting}");
    let one = desk.read("ask_list", json!({ "limit": 1 })).await.unwrap();
    assert_eq!(one["total"], 2);
    assert_eq!(one["left_out"], "1 older: limit 2 gives them too");
    let found = desk.read("ask_search", json!({ "words": "LIGHTER" }));
    assert_eq!(ids(&found.await.unwrap()), ["L1"]);

    let shown = desk.read("ask_show", json!({ "id": "l1" })).await.unwrap();
    assert_eq!(shown["options"][1]["name"], "Oak", "{shown}");
    let mut answer = json!({ "id": "L1", "round": shown["round"], "revision": shown["revision"],
        "verdict": "pick", "options": ["Oak"], "comment": "It lasts" });
    let submit = |answer: &Value, key: &str| {
        let change =
            json!({ "command": "ask_answer", "arguments": answer, "idempotency_key": key });
        desk.call(CHATGPT, "command_change", change)
    };
    let recorded = submit(&answer, "k1").await.unwrap();
    let said = "Robin (on ChatGPT): picked Oak — \"It lasts\"";
    assert_eq!(recorded["recorded"], said, "{recorded}");
    assert_eq!(recorded["title"], "Which gate?");
    assert_eq!(recorded["desk"], "Lamps");
    // Nothing types into the session that waits, and the chat says so.
    let told = recorded["told"].as_str().unwrap();
    assert!(told.starts_with("Not told"), "{told}");
    assert_eq!(submit(&answer, "k1").await.unwrap(), recorded);
    let kept = desk.kept("lamps", "L1").await;
    let given = kept.now.answer.as_ref().unwrap();
    assert_eq!(given.via.as_deref(), Some("ChatGPT"));
    assert_eq!(kept.revision, recorded["revision"].as_i64().unwrap());

    // What the chat saw is no longer what is there.
    let [code, _] = submit(&answer, "k2").await.unwrap_err();
    assert_eq!(code, "ask_changed");
    let next = json!({ "title": "Which hinge?" });
    desk.post("lamps", Some("L1"), next).await;
    let [code, why] = submit(&answer, "k3").await.unwrap_err();
    assert_eq!(code, "old_round", "{why}");
    answer.as_object_mut().unwrap().remove("revision");
    let [_, why] = submit(&answer, "k4").await.unwrap_err();
    assert!(why.contains("revision"), "{why}");

    // The older round is there to read, with who answered it and on what.
    let old = json!({ "id": "L1", "round": 1 });
    let old = desk.read("ask_read", old).await.unwrap();
    assert!(old["text"].as_str().unwrap().contains(said), "{old}");
    let [code, _] = desk
        .read("ask_show", json!({ "id": "D1" }))
        .await
        .unwrap_err();
    assert_eq!(code, "unknown_ask");
}

/// Whose words they are is settled by the connector: a chat names itself
/// neither in an argument nor in `_meta`, and one that calls past the
/// connectors writes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_chat_writes_is_under_the_name_the_connector_gives_it() {
    let Some(desk) = Desk::start("ahjo-desk-names", "").await else {
        return;
    };
    desk.post("lamps", None, gate()).await;
    let comment = json!({ "id": "L1", "text": "Oak is sold out" });
    let params = json!({ "name": "command_change",
        "arguments": { "command": "ask_comment", "arguments": comment },
        "_meta": { "ahjo/chat": "Robin" } });
    let door = desk.door;
    let said = rpc(door, "/mcp/assistant", GROK, "tools/call", params).await;
    assert_eq!(outcome(&said).unwrap()["author"], "Grok");
    let direct = desk.call(GROK, "ask_comment", comment.clone()).await;
    assert_eq!(direct.unwrap()["author"], "Grok");
    for (field, value) in [("author", "Robin"), ("via", "the Desk app")] {
        let mut named = comment.clone();
        named[field] = value.into();
        let [code, why] = desk.change("ask_comment", named).await.unwrap_err();
        assert_eq!(code, "invalid_argument", "{why}");
    }
    let ask = desk.kept("lamps", "L1").await;
    let answer = json!({ "id": "L1", "round": 1, "revision": ask.revision,
        "verdict": "pick", "options": ["Ash"], "via": "the Desk app" });
    let [code, why] = desk.change("ask_answer", answer.clone()).await.unwrap_err();
    assert_eq!(code, "invalid_argument", "{why}");

    // Not through the connectors' door, and at the server itself.
    let mut unsigned = answer;
    unsigned.as_object_mut().unwrap().remove("via");
    let relayed = json!({ "command": "ask_answer", "arguments": unsigned });
    let own = call(desk.node.address, CHATGPT, "command_change", relayed).await;
    let params = json!({ "name": "ask_answer", "arguments": unsigned });
    let at_server = rpc(
        desk.server.address,
        "/mcp/agent",
        CHATGPT,
        "tools/call",
        params,
    );
    for refused in [own, outcome(&at_server.await)] {
        assert_eq!(refused.unwrap_err()[0], "no_chat");
    }
    let kept = desk.kept("lamps", "L1").await;
    assert!(kept.now.answer.is_none());
    let comments = kept.now.comments.iter();
    let comments: Vec<_> = comments.map(|it| (&*it.author, it.is_user)).collect();
    assert_eq!(comments, [("Grok", false), ("Grok", false)]);
}

/// A chat answers nothing it cannot show the user, and ends no work: the
/// refusal says who does, and it may still read and comment.
#[tokio::test(flavor = "multi_thread")]
async fn pictures_and_notices_are_answered_in_the_app_alone() {
    let Some(desk) = Desk::start("ahjo-desk-seen", "").await else {
        return;
    };
    let picture = desk.picture("lamp.png").await;
    let asks = [
        json!({ "title": "This lamp?", "media": [picture] }),
        json!({ "title": "Which lamp?", "options": [{ "name": "Day", "media": [picture] }] }),
        json!({ "kind": "grill", "title": "Lamps", "questions": [
            { "title": "This one?", "media": [picture] }] }),
        json!({ "kind": "completion", "title": "Lamps are lit", "ending": "finished",
            "outcome": "All lit", "evidence": "I looked", "retro": "Buy matches" }),
        json!({ "title": "And without its picture?", "replies": [
            { "mark": "k1", "text": "Moved it", "done": true }] }),
    ];
    for (at, ask) in asks.into_iter().enumerate() {
        let mut id = format!("L{}", at + 1);
        // The last answers the mark on the first one's picture.
        let of_first = (at == 4).then_some("L1");
        if of_first.is_some() {
            id = "L1".into();
            let mark = json!({ "id": "k1", "kind": "pin", "text": "Dim", "media": "m1",
                "points": [[0.5, 0.5]] });
            let marks = AskMark {
                desk: Some("lamps".into()),
                id: id.clone(),
                round: 1,
                revision: None,
                marks: vec![serde_json::from_value::<Mark>(mark).unwrap()],
            };
            desk.instance.call(&marks).await.unwrap();
        }
        let posted = desk.post("lamps", of_first, ask).await;
        assert_eq!(posted.id, id);
        let shown = desk.read("ask_show", json!({ "id": id })).await.unwrap();
        assert!(shown.get("verdicts").is_none(), "{shown}");
        for verdict in ["send back", "close work", "accept", "grill"] {
            let answer = json!({ "id": id, "round": shown["round"],
                "revision": shown["revision"], "verdict": verdict, "comment": "Fine" });
            let [code, why] = desk.change("ask_answer", answer).await.unwrap_err();
            assert_eq!(code, "only_in_the_app", "{id}: {why}");
            assert!(why.contains("Desk app"), "{id}: {why}");
            assert_eq!(shown["refused"], why, "{id}");
        }
        let said = json!({ "id": id, "text": "Robin will look" });
        desk.change("ask_comment", said).await.unwrap();
        assert!(desk.kept("lamps", &id).await.now.answer.is_none());
    }
    let captions = desk.read("ask_show", json!({ "id": "L2" })).await.unwrap();
    assert_eq!(captions["pictures"], json!(["m1: The lamp by day"]));
    let marked = desk.read("ask_read", json!({ "id": "L1", "round": 1 }));
    let marked = marked.await.unwrap()["text"].to_string();
    assert!(marked.contains("Dim") && marked.contains("The lamp by day"));
    let notices = desk.read("ask_list", json!({ "kind": "completion" }));
    assert_eq!(notices.await.unwrap()["asks"][0]["id"], "L4");
}

/// What is long is cut until the chat asks for all of it, and the answer
/// says what was cut and how to have it.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_ask_is_short_until_full_asks_for_it() {
    let Some(desk) = Desk::start("ahjo-desk-long", "").await else {
        return;
    };
    let words = "all the reasons there are ".repeat(400);
    let text = format!("# Ropes\n\n{words}\nThe last line\n");
    let ask = json!({ "title": "Rope?", "question": words, "recommend": words,
        "options": [{ "name": "Hemp", "why": words }],
        "doc": { "name": "ropes.md", "text": text } });
    desk.post("boats", None, ask).await;
    let long = json!({ "id": "B1", "full": true });
    for tool in ["ask_show", "ask_read"] {
        let brief = desk.read(tool, json!({ "id": "B1" })).await.unwrap();
        assert!(brief.to_string().len() < 5_000, "{tool}: {brief}");
        let left_out = brief["left_out"].as_str().unwrap();
        assert!(left_out.contains("full gives"), "{tool}: {left_out}");
        let whole = desk.read(tool, long.clone()).await.unwrap();
        // Of a document's text only ask_read gives all, and the other says so.
        let left_out = whole.get("left_out").map(ToString::to_string);
        assert_eq!(left_out.is_some(), tool == "ask_show", "{tool}: {whole}");
        assert!(left_out.is_none_or(|it| it.contains("ask_read with full")));
        assert!(whole.to_string().len() > 20_000, "{tool}");
    }
    let whole = desk.read("ask_read", long).await.unwrap();
    assert!(whole["text"].as_str().unwrap().ends_with("The last line\n"));
}

/// An answer the user stored is no chat's to see, and none runs what shows it.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_is_told_nothing_of_a_stored_answer() {
    let Some(desk) = Desk::start("ahjo-desk-stored", "").await else {
        return;
    };
    desk.post("lamps", None, gate()).await;
    let one = json!({ "id": "L1", "full": true });
    let mut before = Vec::new();
    for tool in ["ask_show", "ask_read"] {
        before.push(desk.read(tool, one.clone()).await.unwrap());
    }
    before.push(desk.read("ask_list", json!({})).await.unwrap());
    let stored = json!({ "desk": "lamps", "id": "L1", "round": 1, "verdict": "pick",
        "options": ["Oak"], "comment": "secretly" });
    let stored: StoredSave = serde_json::from_value(stored).unwrap();
    desk.instance.call(&stored).await.unwrap();
    for (tool, before) in ["ask_show", "ask_read"].iter().zip(&before) {
        assert_eq!(desk.read(tool, one.clone()).await.unwrap(), *before);
    }
    assert_eq!(desk.read("ask_list", json!({})).await.unwrap(), before[2]);
    let found = desk.read("ask_search", json!({ "words": "secretly" }));
    assert_eq!(found.await.unwrap()["total"], 0);
    let listed = desk.read("stored_list", json!({ "desk": "lamps" })).await;
    let [code, why] = listed.unwrap_err();
    assert!(!why.contains("secretly"), "{code}: {why}");
}

/// A chat answers what is open, never in place of an answer there is, and
/// is told so before it asks the user.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_changes_no_answer_and_answers_nothing_that_is_over() {
    let Some(desk) = Desk::start("ahjo-desk-over", "").await else {
        return;
    };
    for _ in 0..3 {
        desk.post("lamps", None, gate()).await;
    }
    let mine = json!({ "verdict": "pick", "options": ["Ash"], "comment": "My own words" });
    desk.press("L1", mine).await;
    for (id, how) in [("L2", End::Drop), ("L3", End::Withdraw)] {
        let end = AskEnd {
            desk: Some("lamps".into()),
            id: id.into(),
            how,
            round: None,
            comment: String::new(),
        };
        desk.instance.call(&end).await.unwrap();
    }
    for id in ["L1", "L2", "L3"] {
        let before = desk.kept("lamps", id).await;
        let shown = desk.read("ask_show", json!({ "id": id })).await.unwrap();
        assert!(shown.get("verdicts").is_none(), "{shown}");
        let answer = json!({ "id": id, "round": 1, "revision": shown["revision"],
            "verdict": "pick", "options": ["Oak"] });
        let [code, why] = desk.change("ask_answer", answer).await.unwrap_err();
        assert_eq!(code, "not_open", "{why}");
        assert_eq!(shown["refused"], why);
        assert_eq!(desk.kept("lamps", id).await, before);
    }
}

/// A document is answered by who was given its text: the revision comes
/// with that alone, and no other answer names it.
#[tokio::test(flavor = "multi_thread")]
async fn a_document_is_read_before_it_is_answered() {
    let Some(desk) = Desk::start("ahjo-desk-doc", "").await else {
        return;
    };
    let ask = json!({ "title": "Move on?", "doc": { "name": "plan.md", "text": "The hinge\n" } });
    desk.post("lamps", None, ask.clone()).await;
    let shown = desk.read("ask_show", json!({ "id": "L1" })).await.unwrap();
    let brief = desk.read("ask_read", json!({ "id": "L1" })).await.unwrap();
    for said in [&shown, &brief] {
        assert!(said.get("document_read").is_none(), "{said}");
        let left_out = said["left_out"].as_str().unwrap();
        assert!(left_out.contains("plan.md"), "{left_out}");
    }
    let read = desk.read("ask_read", json!({ "id": "L1", "full": true }));
    let read = read.await.unwrap();
    assert!(read["text"].as_str().unwrap().contains("The hinge"));
    let mark = read["document_read"].as_str().unwrap();
    // Nothing else the chat was given stands for it.
    let mut answer = json!({ "id": "L1", "round": 1, "revision": shown["revision"],
        "verdict": "accept" });
    let revision = shown["revision"].to_string();
    for guess in [None, Some(&*revision), Some("plan.md"), Some("")] {
        answer["document_read"] = guess.into();
        let [code, why] = desk.change("ask_answer", answer.clone()).await.unwrap_err();
        assert_eq!(code, "document_unread", "{guess:?}");
        assert!(why.contains("ask_read with full"), "{why}");
        assert!(!why.contains(mark), "{why}");
    }
    // Nor does what a file with the same text, another ask or another round
    // is known by.
    let copy = desk.tmux.dir().join("plan.md");
    std::fs::write(&copy, "The hinge\n").unwrap();
    let copy = desk.call(CHATGPT, "file_read", json!({ "path": copy, "lines": 1 }));
    let version = copy.await.unwrap()["version"].as_str().unwrap().to_owned();
    desk.post("lamps", None, ask.clone()).await;
    let mark_of = async |id: &str| {
        let read = desk.read("ask_read", json!({ "id": id, "full": true }));
        read.await.unwrap()["document_read"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let other = mark_of("L2").await;
    for guess in [&*version, &version[..16.min(version.len())], &other] {
        answer["document_read"] = guess.into();
        let [code, _] = desk.change("ask_answer", answer.clone()).await.unwrap_err();
        assert_eq!(code, "document_unread", "{guess:?}");
    }
    answer["document_read"] = mark.into();
    desk.change("ask_answer", answer.clone()).await.unwrap();
    desk.post("lamps", Some("L1"), ask).await;
    let shown = desk.read("ask_show", json!({ "id": "L1" })).await.unwrap();
    answer["round"] = 2.into();
    answer["revision"] = shown["revision"].clone();
    let [code, _] = desk.change("ask_answer", answer.clone()).await.unwrap_err();
    assert_eq!(code, "document_unread");
    answer["document_read"] = mark_of("L1").await.into();
    desk.change("ask_answer", answer).await.unwrap();

    // A later round says that there were others, and what gives them.
    desk.post("lamps", Some("L1"), gate()).await;
    let shown = desk.read("ask_show", json!({ "id": "L1" })).await.unwrap();
    let left_out = shown["left_out"].as_str().unwrap();
    assert!(left_out.contains("Rounds 1 to 2"), "{left_out}");
}

/// Nor is one answered that shows or links to pictures in its document or
/// in any of its words (what counts as one: `pictures` in the server).
#[tokio::test(flavor = "multi_thread")]
async fn an_ask_whose_words_show_pictures_is_answered_in_the_app_alone() {
    let Some(desk) = Desk::start("ahjo-desk-drawn", "").await else {
        return;
    };
    let look = "See [it](\n  shots/lamp%2Epng)";
    let doc = |text: &str| json!({ "title": "?", "doc": { "name": "plan.md", "text": text } });
    let asks = [
        (doc(look), true),
        (doc("`lamp.png` is in vec![1]; see [it](plan.md)"), false),
        (json!({ "title": "?", "question": look }), true),
        (json!({ "title": "?", "recommend": look }), true),
        (
            json!({ "title": "?", "options": [{ "name": "Ash", "why": look }] }),
            true,
        ),
        (
            json!({ "kind": "grill", "title": "?", "questions": [
            { "title": "?", "question": look }] }),
            true,
        ),
        (
            json!({ "kind": "grill", "title": "?", "questions": [
            { "title": "?", "options": [{ "name": "Ash", "why": look }] }] }),
            true,
        ),
    ];
    for (at, (ask, is_drawn)) in asks.into_iter().enumerate() {
        let id = format!("L{}", at + 1);
        desk.post("lamps", None, ask.clone()).await;
        let shown = desk.read("ask_show", json!({ "id": id })).await.unwrap();
        assert_eq!(shown.get("verdicts").is_none(), is_drawn, "{ask}: {shown}");
        let read = desk.read("ask_read", json!({ "id": id, "full": true }));
        let answer = json!({ "id": id, "round": 1, "verdict": "marks", "comment": "Yes",
            "revision": shown["revision"],
            "document_read": read.await.unwrap()["document_read"] });
        let answered = desk.change("ask_answer", answer).await;
        let code = answered.err().map(|[code, _]| code);
        assert_eq!(
            code.as_deref(),
            is_drawn.then_some("only_in_the_app"),
            "{ask}"
        );
    }
}

/// A question's answer took the recommendation only where it is that option.
#[tokio::test(flavor = "multi_thread")]
async fn rec_is_for_the_recommended_option_alone() {
    let Some(desk) = Desk::start("ahjo-desk-rec", "").await else {
        return;
    };
    let options = json!([{ "name": "Ash" }, { "name": "Oak" }]);
    let ask = json!({ "kind": "grill", "title": "Gate", "questions": [
        { "title": "Wood?", "options": options, "recommend": "B: it lasts" },
        { "title": "Hinge?", "options": options }] });
    desk.post("lamps", None, ask).await;
    let shown = desk.read("ask_show", json!({ "id": "L1" })).await.unwrap();
    let submit = |answers: Value| {
        let answer = json!({ "id": "L1", "round": 1, "revision": shown["revision"],
            "verdict": "grill", "answers": answers });
        desk.change("ask_answer", answer)
    };
    for wrong in [
        json!({ "q1": { "pick": "Ash", "rec": true } }),
        json!({ "q2": { "pick": "Ash", "rec": true } }),
        json!({ "q1": { "comment": "Yes", "rec": true } }),
    ] {
        let [code, why] = submit(wrong).await.unwrap_err();
        assert_eq!(code, "invalid_argument", "{why}");
    }
    let taken = submit(json!({ "q1": { "pick": "Oak", "rec": true } }));
    let said = taken.await.unwrap()["recorded"].to_string();
    assert!(said.contains("took the recommendation, B. Oak"), "{said}");
}

/// One setting leaves the answering out: chats then read and comment.
#[tokio::test(flavor = "multi_thread")]
async fn chats_answer_false_leaves_reading_and_comments() {
    let desks = DESKS.replace("[desk]\n", "[desk]\nchats_answer = false\n");
    let Some(desk) = Desk::of("ahjo-desk-comment", &desks, "").await else {
        return;
    };
    desk.post("lamps", None, gate()).await;
    let query = json!({ "query": "desk answer" });
    let found = desk.call(CHATGPT, "command_search", query).await.unwrap();
    assert!(!found.to_string().contains("ask_answer"), "{found}");
    let shown = desk.read("ask_show", json!({ "id": "L1" })).await.unwrap();
    assert!(shown.get("verdicts").is_none(), "{shown}");
    assert!(shown["refused"].as_str().unwrap().contains("comment"));
    let answer = json!({ "id": "L1", "round": 1, "revision": shown["revision"],
        "verdict": "pick", "options": ["Oak"] });
    desk.change("ask_answer", answer).await.unwrap_err();
    let said = json!({ "id": "L1", "text": "Oak is sold out" });
    desk.change("ask_comment", said).await.unwrap();
    let kept = desk.kept("lamps", "L1").await.now;
    assert!(kept.answer.is_none() && kept.comments.len() == 1);
}

/// With the Desk in the connectors, no file tool of theirs opens what the
/// Desk keeps, though a root holds it and the config serves it.
#[tokio::test(flavor = "multi_thread")]
async fn the_desks_own_folders_are_withheld_with_nothing_configured() {
    let desks = DESKS.replace("[desk]\n", "[desk]\nmedia = \"@/pictures\"\n")
        + "[desk.backup]\nfolder = \"@/backups\"\n";
    let Some(desk) = Desk::of("ahjo-desk-files", &desks, "").await else {
        return;
    };
    let shown = desk.tmux.dir();
    for file in [
        shown.join(INSTALLED).join("main.toml"),
        shown.join(INSTALLED).join("data/kept.txt"),
        shown.join("pictures/kept.txt"),
        shown.join("backups/kept.txt"),
    ] {
        if !file.exists() {
            std::fs::write(&file, "kept").unwrap();
        }
        let read = json!({ "path": file });
        call(desk.node.address, CHATGPT, "file_read", read.clone())
            .await
            .unwrap();
        let refused = desk.call(CHATGPT, "file_read", read).await;
        assert_eq!(
            refused.unwrap_err()[0],
            "outside_roots",
            "{}",
            file.display()
        );
    }
    let beside = shown.join("beside.txt");
    std::fs::write(&beside, "beside").unwrap();
    let read = json!({ "path": beside });
    desk.call(CHATGPT, "file_read", read).await.unwrap();
}

/// A Desk file that cannot be read may name any folder: the node starts and
/// says so, and no file is open to a chat until the file reads. Then the
/// folders it names are withheld, and the rest are open.
#[tokio::test(flavor = "multi_thread")]
async fn a_desk_file_that_cannot_be_read_withholds_every_file() {
    let Some(desk) = Desk::start("ahjo-desk-unread", "").await else {
        return;
    };
    let shown = desk.tmux.dir();
    let other = shown.join(INSTALLED).join("other.toml");
    let elsewhere = shown.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let (beside, kept) = (shown.join("beside.txt"), elsewhere.join("kept.txt"));
    for file in [&beside, &kept] {
        std::fs::write(file, "words").unwrap();
    }
    let good = format!("[server]\ndata = {elsewhere:?}\n");
    let unread = [
        "[server]\n".into(),
        good.clone() + "newer = 1\n",
        "[".into(),
    ];
    for text in unread {
        std::fs::write(&other, &text).unwrap();
        let bridge = format!("http://{}/mcp/agent", desk.server.address);
        let node = node_on(&desk.tmux, &format!("[desk]\nbridge = {bridge:?}\n"));
        let door = node.door();
        let areas = json!({ "command": "area_list", "arguments": {} });
        let areas = |at| call(at, CHATGPT, "command_read", areas.clone());
        let said = areas(node.address).await.unwrap().to_string();
        assert!(said.contains("other.toml"), "{text}: {said}");
        // A chat hears that there is one, and not what it says.
        let said = areas(door).await.unwrap().to_string();
        assert!(said.contains("a settings file of the Desk"), "{said}");
        assert!(!said.contains("other.toml"), "{text}: {said}");

        let asked = [
            ("file_read", json!({ "path": beside })),
            ("file_list", json!({ "path": shown })),
            ("file_list", json!({})),
            ("file_write", json!({ "path": beside, "text": "x" })),
        ];
        for (tool, arguments) in asked {
            let refused = call(door, CHATGPT, tool, arguments).await;
            let [code, why] = refused.expect_err(&format!("{text}: {tool}"));
            assert_eq!(code, "outside_roots", "{tool}: {why}");
            assert!(why.contains("settings file of the Desk"), "{tool}: {why}");
        }
        let read = |file| json!({ "path": file });
        call(node.address, CHATGPT, "file_read", read(&beside))
            .await
            .expect("the user's own calls reach it");

        std::fs::write(&other, &good).unwrap();
        call(door, CHATGPT, "file_read", read(&beside))
            .await
            .unwrap();
        let refused = call(door, CHATGPT, "file_read", read(&kept)).await;
        assert_eq!(refused.unwrap_err()[0], "outside_roots");
        let said = areas(node.address).await.unwrap().to_string();
        assert!(!said.contains("other.toml"), "{said}");
    }
}

/// Another address of the Desk's server gives other tools, so the node
/// does not start on it.
#[test]
fn a_bridge_that_is_not_the_agents_address_is_refused() {
    let Some(tmux) = Server::start_in("ahjo-desk-bridge") else {
        return;
    };
    for path in ["", "/mcp", "/mcp/desk", "/x/mcp/agent"] {
        let config = tmux.dir().join("config.toml");
        let bridge = format!("[desk]\nbridge = \"http://127.0.0.1:9{path}\"\n");
        std::fs::write(&config, bridge).unwrap();
        let mut serve = Command::new(env!("CARGO_BIN_EXE_ahjo"));
        serve
            .args(["serve", "--listen", "127.0.0.1:0", "--config"])
            .arg(&config);
        for (name, folder) in [
            ("HOME", "home"),
            ("XDG_CONFIG_HOME", "xdg"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
        ] {
            serve.env(name, tmux.dir().join(folder));
        }
        let said = serve.output().unwrap();
        let why = String::from_utf8_lossy(&said.stderr);
        assert!(
            !said.status.success() && why.contains("/mcp/agent"),
            "{path}: {why}"
        );
    }
}

/// Nor does another server that does not answer keep the Desk from a chat.
#[tokio::test(flavor = "multi_thread")]
async fn a_brain_that_does_not_answer_leaves_the_desk() {
    let (_kept, away) = nobody();
    let brain = format!("[brain]\nbridge = \"http://{away}/mcp\"\n");
    let Some(desk) = Desk::start("ahjo-desk-alone", &brain).await else {
        return;
    };
    desk.post("lamps", None, gate()).await;
    let waiting = desk.read("ask_list", json!({})).await.unwrap();
    assert_eq!(waiting["asks"][0]["id"], "L1");
    let [code, why] = desk.read("brain_map", json!({})).await.unwrap_err();
    assert_eq!(code, "unreachable");
    assert!(why.contains("brain") && !why.contains("Desk"), "{why}");
}

/// An address that refuses every connection for as long as the socket is
/// kept: it is taken, so nothing else serves there, and does not listen.
fn nobody() -> (tokio::net::TcpSocket, SocketAddr) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let address = socket.local_addr().unwrap();
    (socket, address)
}

/// A Desk that does not answer takes nothing else with it, and what fails
/// says that it is the Desk.
#[tokio::test(flavor = "multi_thread")]
async fn a_desk_that_does_not_answer_is_named_and_the_rest_works() {
    let Some(tmux) = Server::start_in("ahjo-desk-away") else {
        return;
    };
    let (_kept, away) = nobody();
    let bridge = format!("[desk]\nbridge = \"http://{away}/mcp/agent\"\n");
    let node = node_on(&tmux, &bridge);
    let door = node.door();
    let query = json!({ "query": "machine cpu" });
    let found = call(door, CHATGPT, "command_search", query).await.unwrap();
    assert_eq!(found["commands"][0]["name"], "host_show", "{found}");
    let hint = "The desk tools could not be searched now.";
    assert!(found["hint"].as_str().unwrap().contains(hint), "{found}");
    let host = json!({ "command": "host_show" });
    call(door, CHATGPT, "command_read", host).await.unwrap();
    let asks = json!({ "command": "ask_list", "arguments": {} });
    let refused = call(door, CHATGPT, "command_read", asks).await;
    let [code, why] = refused.unwrap_err();
    assert_eq!(code, "unreachable");
    assert!(why.starts_with("the Desk's server at "), "{why}");
}
