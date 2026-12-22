//! What a chat may do on the desk, and what it is told of what is kept from
//! chats: calls that name one in their `_meta`, as a node passes them on.
#![cfg(unix)]

mod home;

use ahjo_desk_contract::{Ask, AskShow, DeskList, NAMES, OPEN_TO_CHATS};
use home::{Home, http};
use serde_json::{Value, json};

const YARD: &str = "[desk]\nuser = \"Robin\"\n\
    [desk.desks.yard]\nname = \"Yard\"\nprefix = \"Y\"\n\
    [desk.desks.den]\nname = \"Den\"\nprefix = \"D\"\nnot_for_chats = true\n";

/// Runs a tool as the server's MCP clients do, with this `_meta`: its answer,
/// or the code and words of its refusal.
fn tool(home: &Home, meta: &Value, name: &str, args: &Value) -> Result<Value, (String, String)> {
    let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                         "params": {"name": name, "arguments": args, "_meta": meta}})
    .to_string();
    let request = format!(
        "POST /mcp\nContent-Type: application/json\nContent-Length: {}",
        message.len()
    );
    let page = http(home, &request, message.as_bytes());
    let answer: Value = serde_json::from_slice(&page.body).unwrap();
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str();
    let said: Value = serde_json::from_str(text.unwrap_or_else(|| panic!("{answer}"))).unwrap();
    match result["isError"] == true {
        false => Ok(said),
        true => {
            let word = |field: &str| said[field].as_str().unwrap().to_owned();
            Err((word("code"), word("message")))
        }
    }
}

fn chat(home: &Home, name: &str, args: &Value) -> Result<Value, (String, String)> {
    tool(home, &json!({"ahjo/chat": "ChatGPT"}), name, args)
}

/// Why a chat was refused `bad_ask`.
fn refused(home: &Home, name: &str, args: &Value) -> String {
    let (code, why) = chat(home, name, args).unwrap_err();
    assert_eq!(code, "bad_ask", "{why}");
    why
}

/// Posts an ask of this kind on the yard's desk.
fn ask(home: &Home, title: &str, more: &[&str]) {
    let words = ["ask", "--project", "yard", "--bead", "yard-1"];
    let title = ["--title", title];
    home.desk(&[&words[..], &title, more].concat());
}

fn show(home: &Home, id: &str) -> Ask {
    let (desk, id) = (Some("yard".into()), id.into());
    home.call(&AskShow { desk, id }).unwrap()
}

fn ids(asks: &Value) -> Vec<&str> {
    let asks = asks.as_array().unwrap().iter();
    asks.map(|ask| ask["id"].as_str().unwrap()).collect()
}

/// Also one added since: it is closed until the contract lists it. And the
/// server's own commands, which are no area's.
#[test]
fn a_chat_runs_the_commands_listed_for_it_and_no_other() {
    let home = Home::new(YARD);
    let _server = home.serve_on("yard");
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let request = format!(
        "POST /mcp\nContent-Type: application/json\nContent-Length: {}",
        list.len()
    );
    let page = http(&home, &request, list.as_bytes());
    let listed: Value = serde_json::from_slice(&page.body).unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap();
    let tools: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(NAMES.iter().all(|name| tools.contains(name)), "{tools:?}");
    assert!(tools.len() > NAMES.len(), "the server's own: {tools:?}");

    let mut open = Vec::new();
    for name in tools {
        // No command takes this, so none that is open does anything.
        let (code, why) = chat(&home, name, &json!({"nothing": 1})).unwrap_err();
        match code.as_str() {
            "forbidden" => assert_eq!(why, format!("{name} is not open to chats")),
            _ => open.push(name),
        }
    }
    let mut meant = OPEN_TO_CHATS.to_vec();
    open.sort_unstable();
    meant.sort_unstable();
    assert_eq!(open, meant);

    // A name that does not read is a chat's all the same.
    for name in [json!(""), json!(7), json!(null), json!({"name": "x"})] {
        let meta = json!({"ahjo/chat": name});
        let (code, _) = tool(&home, &meta, "ask_sync", &json!({"desk": "yard"})).unwrap_err();
        assert_eq!(code, "forbidden", "{meta}");
    }
    // Whoever names none is no chat.
    tool(&home, &json!({}), "ask_sync", &json!({"desk": "yard"})).unwrap();
}

#[test]
fn an_ask_kept_from_chats_is_not_there_for_one() {
    let home = Home::new(YARD);
    let _server = home.serve_on("yard");
    ask(&home, "Oak for the gate?", &["--kind", "decide"]);
    ask(&home, "Oak for the vault?", &["--not-for-chats"]);
    // Kept since its second round, and in the third that does not say so.
    ask(&home, "Oak for the well?", &[]);
    ask(&home, "Oak, still?", &["--round", "Y3", "--not-for-chats"]);
    ask(&home, "Oak, then?", &["--round", "Y3"]);
    assert!(show(&home, "Y3").now.posted.not_for_chats);

    let yard = |more: Value| {
        let mut args = json!({"desk": "yard"});
        let more = more.as_object().unwrap().clone();
        args.as_object_mut().unwrap().extend(more);
        args
    };
    for name in ["ask_show", "ask_read", "ask_comment", "ask_answer"] {
        let words = |id: &str| {
            let args = match name {
                "ask_comment" => json!({"id": id, "round": 9, "text": "Hm."}),
                "ask_answer" => json!({"id": id, "round": 9, "revision": 1, "verdict": "accept"}),
                _ => json!({"id": id}),
            };
            chat(&home, name, &yard(args)).unwrap_err()
        };
        let none = words("Y9");
        assert_eq!(none.0, "unknown_ask");
        for id in ["Y2", "Y3"] {
            let (code, why) = words(id);
            assert_eq!((code, why.replace(id, "Y9")), none, "{name}");
        }
    }
    assert!(show(&home, "Y3").now.comments.is_empty());

    let listed = chat(&home, "ask_list", &yard(json!({}))).unwrap();
    assert_eq!(ids(&listed["asks"]), ["Y1"]);
    assert_eq!(listed["change"], 1, "not the last change of all");
    let found = chat(&home, "ask_search", &json!({"words": "oak"})).unwrap();
    assert_eq!(found["total"], 1);
    assert_eq!(found["asks"][0]["ask"]["id"], "Y1");

    // For everybody else all three are there.
    let app = json!({});
    let listed = tool(&home, &app, "ask_list", &yard(json!({}))).unwrap();
    assert_eq!(ids(&listed["asks"]), ["Y1", "Y2", "Y3"]);
    let found = tool(&home, &app, "ask_search", &json!({"words": "oak"})).unwrap();
    assert_eq!(found["total"], 3);
}

#[test]
fn a_desk_kept_from_chats_is_not_there_for_one() {
    let home = Home::new(YARD);
    let _server = home.serve_on("yard");
    let den = ["ask", "--project", "den", "--bead", "den-1"];
    home.desk(&[&den[..], &["--title", "Oak for the den?"]].concat());

    let listed = chat(&home, "desk_list", &json!({})).unwrap();
    assert_eq!(listed["desks"].as_array().unwrap().len(), 1);
    assert_eq!(listed["desks"][0]["key"], "yard");
    assert_eq!(listed["keeps_from_chats"], true);
    for (name, args) in [
        ("desk_list", json!({})),
        ("ask_list", json!({})),
        ("ask_search", json!({"words": "oak"})),
        ("ask_show", json!({"id": "D1"})),
    ] {
        let words = |desk: &str| {
            let mut args = args.clone();
            args["desk"] = json!(desk);
            chat(&home, name, &args).unwrap_err()
        };
        let (code, why) = words("den");
        assert_eq!(code, "unknown_desk");
        assert_eq!(why.replace("den", "sea"), words("sea").1, "{name}");
    }
    // Nor does leaving the desk out say that there is another.
    let listed = chat(&home, "ask_list", &json!({})).unwrap();
    assert_eq!(listed["asks"], json!([]));
    let found = chat(&home, "ask_search", &json!({"words": "oak"})).unwrap();
    assert_eq!(found["total"], 0);

    let desks = home.call(&DeskList::default()).unwrap();
    assert_eq!(desks.desks.len(), 2);
    assert!(desks.keeps_from_chats);
}

#[test]
fn a_server_whose_desks_are_all_kept_from_chats_names_none() {
    let home = Home::new("[desk.desks.den]\nprefix = \"D\"\nnot_for_chats = true\n");
    let _server = home.serve();
    let (code, why) = chat(&home, "ask_list", &json!({})).unwrap_err();
    assert_eq!(code, "unknown_desk");
    assert!(!why.contains("den"), "{why}");
}

#[test]
fn a_chat_comments_as_itself() {
    let home = Home::new(YARD);
    let _server = home.serve_on("yard");
    ask(&home, "Which wood?", &[]);
    let said = json!({"desk": "yard", "id": "Y1", "text": "Oak lasts."});
    for (field, name) in [("author", "Robin"), ("author", "kim"), ("session", "lead")] {
        let mut args = said.clone();
        args[field] = json!(name);
        let why = refused(&home, "ask_comment", &args);
        assert!(why.contains("chat's own name"), "{why}");
    }
    chat(&home, "ask_comment", &said).unwrap();
    let comments = show(&home, "Y1").now.comments;
    assert_eq!(comments.len(), 1);
    assert_eq!(
        (&*comments[0].author, comments[0].is_user),
        ("ChatGPT", false)
    );
    // A chat called as the user is does not pass for them.
    let robin = json!({"ahjo/chat": "robin"});
    let (code, _) = tool(&home, &robin, "ask_comment", &said).unwrap_err();
    assert_eq!(code, "bad_ask");
}

#[test]
fn an_answer_from_a_chat_says_so_and_only_to_what_the_chat_could_show() {
    let home = Home::new(YARD);
    home.file("oak.png", "oak");
    let _server = home.serve_on("yard");
    ask(
        &home,
        "Which wood?",
        &["--kind", "decide", "--option", "Oak"],
    );
    let pick = json!({"desk": "yard", "id": "Y1", "round": 1, "revision": 1,
                      "verdict": "pick", "options": ["Oak"]});
    let with = |field: &str, value: Value| {
        let mut args = pick.clone();
        args[field] = value;
        refused(&home, "ask_answer", &args)
    };
    assert!(with("revision", Value::Null).contains("revision"));
    assert!(with("via", json!("the desk")).contains("via"));
    let file = json!([{"name": "a.txt", "hash": "ab".repeat(32), "size": 1}]);
    assert!(with("attachments", file).contains("files"));
    assert_eq!(show(&home, "Y1").now.answer, None);
    chat(&home, "ask_answer", &pick).unwrap();
    let answer = show(&home, "Y1").now.answer.unwrap();
    assert_eq!(
        (&*answer.by, answer.via.as_deref()),
        ("Robin", Some("ChatGPT"))
    );
    let (code, _) = chat(&home, "ask_answer", &pick).unwrap_err();
    assert_eq!(code, "ask_changed", "it was shown what is no longer so");

    ask(&home, "See it", &[]);
    ask(&home, "Turn the tap", &["--kind", "do"]);
    ask(
        &home,
        "This one?",
        &["--kind", "decide", "--media", "oak.png"],
    );
    let text = home.file("plan.md", "One lamp.\n");
    let text = ["--kind", "decide", "--text", text.to_str().unwrap()];
    ask(&home, "The plan", &text);
    let mark = json!({"desk": "yard", "id": "Y5", "round": 1, "marks": [
        {"id": "d1", "kind": "note", "text": "Two", "start": 0, "end": 3, "quote": "One"}]});
    tool(&home, &json!({}), "ask_mark", &mark).unwrap();
    for (id, why) in [
        ("Y2", "asks for a look"),
        ("Y3", "by hand"),
        ("Y4", "pictures"),
        ("Y5", "marks"),
    ] {
        let args = json!({"desk": "yard", "id": id, "round": 1, "verdict": "accept",
                          "revision": show(&home, id).revision});
        let said = refused(&home, "ask_answer", &args);
        assert!(said.contains(why), "{id}: {said}");
        assert_eq!(show(&home, id).now.answer, None);
    }
}

/// A key makes a retry safe, and its answer is the first call's: not another
/// caller's, which may hold more than a chat may know.
#[test]
fn a_chats_key_is_its_own() {
    let home = Home::new(YARD);
    let _server = home.serve_on("yard");
    ask(&home, "Which wood?", &["--not-for-chats"]);
    let said = json!({"desk": "yard", "id": "Y1", "text": "Hm.", "idempotency_key": "k"});
    tool(&home, &json!({}), "ask_comment", &said).unwrap();
    let (code, _) = chat(&home, "ask_comment", &said).unwrap_err();
    assert_eq!(code, "unknown_ask");
    assert_eq!(show(&home, "Y1").now.comments.len(), 1);
}

#[test]
fn a_file_says_that_an_ask_is_kept_from_chats() {
    let home = Home::new(YARD);
    let _server = home.serve_on("yard");
    let post = |kept: &str| {
        let ask =
            format!("{{\"bead\": \"yard-1\", \"title\": \"Which?\", \"not_for_chats\": {kept}}}");
        home.file("ask.json", ask);
        home.run(&["ask", "--project", "yard", "--file", "ask.json"])
    };
    let (_, err, code) = post("\"yes\"");
    assert_eq!(code, 1);
    assert!(err.contains("not_for_chats is true or false"), "{err}");
    assert_eq!(post("true").2, 0);
    assert!(show(&home, "Y1").now.posted.not_for_chats);
}
