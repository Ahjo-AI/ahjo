//! The node's MCP contract, as a client meets it on the whole binary:
//! what each command does is a reviewed baseline (`effects.txt`), the tool
//! sets' `command_read` and `command_change` run the command they name and
//! keep its outcome, and the protocol says a command's failure as a tool
//! result but an unknown tool as a JSON-RPC error. Every answer here is
//! also checked against its output schema (`check-outputs`).
#![cfg(unix)]

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::process::Command;

use ahjo_testkit::{process::Node, tmux::Server};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Set to regenerate `tests/effects.txt` from what the node lists.
const BLESS: &str = "AHJO_BLESS_EFFECTS";

/// A node of the test's own with its own tmux server and one files root,
/// its scratch folder; `None` where there is no tmux.
fn fresh_node(label: &str) -> Option<(Server, Node)> {
    fresh_node_with(label, "")
}

/// As [`fresh_node`], with `more` config after its own.
fn fresh_node_with(label: &str, more: &str) -> Option<(Server, Node)> {
    Some(node_on(Server::start_in(label)?, more))
}

/// A node on `tmux`, its scratch folder the one files root and the place of
/// `launch.conf`, if the test writes it, with `more` config after its own.
fn node_on(tmux: Server, more: &str) -> (Server, Node) {
    let config = tmux.dir().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[terminals]\nsocket = {:?}\nlaunch = \"launch.conf\"\n\
             [files]\nroots = [{:?}]\n{more}",
            tmux.socket_path(),
            tmux.dir()
        ),
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ahjo"));
    // A test's stand-ins for other programs, where it writes any.
    let mut path = std::ffi::OsString::from(tmux.dir().join("bin"));
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    command
        .args(["serve", "--config"])
        .arg(&config)
        .env("PATH", path)
        .env("HOME", tmux.dir())
        .env("XDG_CONFIG_HOME", tmux.dir().join("xdg"))
        .env("XDG_DATA_HOME", tmux.dir().join("data"))
        .env("XDG_STATE_HOME", tmux.dir().join("state"));
    let node = Node::start(&mut command, "127.0.0.1:0".parse().unwrap());
    (tmux, node)
}

/// The files called `name` anywhere under `dir`.
fn files_named(dir: &std::path::Path, name: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() && !path.is_symlink() {
            found.extend(files_named(&path, name));
        } else if path.file_name().is_some_and(|n| n == name) {
            found.push(path);
        }
    }
    found
}

/// One JSON-RPC request to `path`: the whole answer, `result` or `error`.
async fn rpc(node: SocketAddr, path: &str, method: &str, params: Value) -> Value {
    rpc_as(node, path, "-", method, params).await
}

/// As [`rpc`], by a client whose User-Agent is `agent`.
async fn rpc_as(node: SocketAddr, path: &str, agent: &str, method: &str, params: Value) -> Value {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
    let mut stream = tokio::net::TcpStream::connect(node).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {node}\r\nContent-Type: application/json\r\n\
         User-Agent: {agent}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{path}: {response}");
    serde_json::from_str(body).unwrap()
}

async fn list(node: SocketAddr, path: &str) -> Vec<Value> {
    let asked = json!({ "_meta": { "ahjo/outputs": true } });
    let answer = rpc(node, path, "tools/list", asked).await;
    answer["result"]["tools"].as_array().unwrap().clone()
}

/// `tools/call` of `tool` on `path`: its result, which must be one.
async fn call(node: SocketAddr, path: &str, tool: &str, arguments: Value) -> Value {
    let params = json!({ "name": tool, "arguments": arguments });
    let answer = rpc(node, path, "tools/call", params).await;
    assert!(answer.get("error").is_none(), "{tool}: {answer}");
    answer["result"].clone()
}

/// The error a failed tool result carries in its text.
fn error_of(result: &Value) -> Value {
    assert_eq!(result["isError"], true, "{result}");
    assert!(result.get("structuredContent").is_none(), "{result}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// What a tool's annotations say it does, in [`ahjo_node_kit::Effect`]'s
/// words; any other combination of hints is no effect.
fn effect(tool: &Value) -> String {
    let hints = &tool["annotations"];
    let word = match (
        &hints["readOnlyHint"],
        &hints["destructiveHint"],
        &hints["idempotentHint"],
    ) {
        (Value::Bool(true), Value::Null, Value::Null) => "reads",
        (Value::Bool(false), Value::Bool(false), Value::Null) => "writes",
        (Value::Bool(false), Value::Bool(false), Value::Bool(true)) => "sets",
        (Value::Bool(false), Value::Bool(true), Value::Null) => "destroys",
        _ => panic!("{}'s annotations name no effect: {hints}", tool["name"]),
    };
    match &hints["openWorldHint"] {
        Value::Bool(true) => format!("{word} open-world"),
        Value::Bool(false) => word.to_owned(),
        other => panic!("{}'s openWorldHint is {other}", tool["name"]),
    }
}

/// Every command's effect and whether it reaches beyond this machine, as
/// MCP clients read them from the annotations, is the reviewed list in
/// `tests/effects.txt`: changing one (ChatGPT asks before a tool that does
/// not only read; a client may retry one that sets) is a visible diff.
#[tokio::test(flavor = "multi_thread")]
async fn every_commands_effect_is_the_reviewed_one() {
    let Some((_tmux, node)) = fresh_node("ahjo-effects") else {
        return;
    };
    let mut listed = String::from(
        "# Each command's effect as its MCP annotations say it, reviewed: reads,\n\
         # writes, sets or destroys (ahjo_node_kit::Effect), and open-world when it\n\
         # reaches beyond this machine. Regenerate with AHJO_BLESS_EFFECTS=1.\n",
    );
    let mut tools = list(node.address, "/mcp").await;
    // The tool sets' own tools, once.
    for set in ahjo::TOOL_SETS {
        for tool in list(node.address, &format!("/mcp/{}", set.name)).await {
            if ahjo_node_kit::mcp::SET_TOOLS.contains(&tool["name"].as_str().unwrap())
                && !tools.iter().any(|t| t["name"] == tool["name"])
            {
                tools.push(tool);
            }
        }
    }
    for tool in &tools {
        writeln!(
            listed,
            "{} {}",
            tool["name"].as_str().unwrap(),
            effect(tool)
        )
        .unwrap();
    }
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/effects.txt");
    if std::env::var_os(BLESS).is_some() {
        std::fs::write(path, &listed).unwrap();
        return;
    }
    let reviewed = std::fs::read_to_string(path).unwrap_or_default();
    if reviewed != listed {
        let mut diff = String::new();
        let (old, new): (Vec<&str>, Vec<&str>) =
            (reviewed.lines().collect(), listed.lines().collect());
        for line in &old {
            if !new.contains(line) {
                writeln!(diff, "- {line}").unwrap();
            }
        }
        for line in &new {
            if !old.contains(line) {
                writeln!(diff, "+ {line}").unwrap();
            }
        }
        panic!(
            "the commands' effects differ from tests/effects.txt:\n{diff}\
             If the change is meant, review each line against what the command does \
             and run this test again with {BLESS}=1."
        );
    }
}

/// A PNG's signature and header, saying it is `width` by `height`.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes.extend(b"\x08\x02\0\0\0");
    bytes
}

/// Each tool set lists its commands as `/mcp` does (the same annotations,
/// and output schemas only when asked), and its `command_read` runs the command it names and keeps its outcome:
/// the structured result, an error with its code, and an image as image
/// content. `command_read` refuses a change and names the set's own tool
/// for it, and that tool runs it; a change with no tool of its own runs
/// with `command_change`.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_sets_relay_to_the_named_command_and_keep_its_outcome() {
    let Some((tmux, node)) = fresh_node("ahjo-sets") else {
        return;
    };
    let address = node.address;
    let root = tmux.dir().to_str().unwrap().to_owned();
    std::fs::create_dir(tmux.dir().join("shots")).unwrap();
    std::fs::write(tmux.dir().join("shots/home.png"), png(4, 3)).unwrap();
    let every = list(address, "/mcp").await;
    for set in ahjo::TOOL_SETS {
        let path = format!("/mcp/{}", set.name);
        let unasked = rpc(address, &path, "tools/list", json!({})).await;
        for tool in unasked["result"]["tools"].as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            assert!(tool.get("outputSchema").is_none(), "{path} {name}");
            if let Some(command) = every.iter().find(|c| c["name"] == name) {
                assert_eq!(tool["annotations"], command["annotations"], "{path} {name}");
            }
        }
        let tools = list(address, &path).await;
        let set_tool = |name: &str| tools.iter().find(|t| t["name"] == name).cloned().unwrap();
        assert_eq!(effect(&set_tool("command_read")), "reads", "{path}");
        assert_eq!(effect(&set_tool("command_change")), "destroys", "{path}");

        // A result is the command's own.
        let listed = call(address, "/mcp", "file_list", json!({ "path": root })).await;
        let read = json!({ "command": "file_list", "arguments": { "path": root } });
        let relayed = call(address, &path, "command_read", read).await;
        assert_eq!(relayed["isError"], false, "{path}: {relayed}");
        assert_eq!(
            relayed["structuredContent"], listed["structuredContent"],
            "{path}"
        );
        assert_eq!(relayed["content"], listed["content"], "{path}");

        // So is an error, with its code.
        let missing = json!({ "path": format!("{root}/not-there") });
        let direct = error_of(&call(address, "/mcp", "file_read", missing.clone()).await);
        let read = json!({ "command": "file_read", "arguments": missing });
        let relayed = error_of(&call(address, &path, "command_read", read).await);
        assert_eq!(relayed["code"], direct["code"], "{path}");
        assert_eq!(relayed, direct, "{path}");

        // And an image, as image content and in the structured result.
        let image = json!({ "folder": format!("{root}/shots"), "path": "home.png" });
        let direct = call(address, "/mcp", "file_read_image", image.clone()).await;
        let read = json!({ "command": "file_read_image", "arguments": image });
        let relayed = call(address, &path, "command_read", read).await;
        assert_eq!(relayed["content"][1]["type"], "image", "{path}: {relayed}");
        assert_eq!(relayed["content"][1]["mimeType"], "image/png", "{path}");
        assert_eq!(relayed["content"], direct["content"], "{path}");
        assert_eq!(
            relayed["structuredContent"], direct["structuredContent"],
            "{path}"
        );
        assert_eq!(
            relayed["structuredContent"]["image"]["data"], relayed["content"][1]["data"],
            "{path}"
        );

        // command_read refuses what changes anything, and runs nothing.
        let folder = tmux.dir().join(format!("made-by-{}", set.name));
        let create = json!({ "path": folder.to_str().unwrap() });
        let read = json!({ "command": "file_create_folder", "arguments": create });
        let refused = error_of(&call(address, &path, "command_read", read).await);
        assert_eq!(refused["code"], "not_read_only", "{path}: {refused}");
        assert!(
            refused["message"]
                .as_str()
                .unwrap()
                .contains("run it with command_change"),
            "{path}: {refused}"
        );
        assert!(
            !folder.exists(),
            "{path}: command_read ran file_create_folder"
        );
        let made = call(address, &path, "file_create_folder", create.clone()).await;
        assert_eq!(made["isError"], false, "{path}: {made}");
        assert!(folder.is_dir(), "{path}: file_create_folder did not run");

        // A change the set has no tool of its own for runs with command_change.
        let found = call(
            address,
            &path,
            "command_search",
            json!({ "query": "harness_create_hook" }),
        )
        .await;
        let first = &found["structuredContent"]["commands"][0];
        assert_eq!(first["run_with"], "command_change", "{path}: {found}");

        // A command the node does not have is named as such.
        let unknown = json!({ "command": "file_shred", "arguments": {} });
        let refused = error_of(&call(address, &path, "command_read", unknown).await);
        assert_eq!(refused["code"], "unknown_command", "{path}: {refused}");
    }
}

/// The commands `command_search` leaves out on purpose, being for the app:
/// they run by name like any other.
const UNSEARCHED: &[&str] = &["scheduled_list_capabilities", "scheduled_show_session"];

/// Every command the node lists can be done through each connector's tool
/// set: by the tool of its name, or named to command_read or command_change,
/// whichever command_search says. Only the brain's are left to the brain's
/// own tools, which a set forwards. Nothing runs: each is called with an
/// argument no command takes, which the command itself refuses first.
#[tokio::test(flavor = "multi_thread")]
async fn a_connector_reaches_every_command() {
    let Some((_tmux, node)) = fresh_node("ahjo-parity") else {
        return;
    };
    let every = list(node.address, "/mcp").await;
    assert!(every.len() > 100, "{} commands", every.len());
    let wrong = json!({ "no_such_argument": true });
    let mut unreached = Vec::new();
    for set in ahjo::TOOL_SETS {
        let path = format!("/mcp/{}", set.name);
        let own = list(node.address, &path).await;
        for command in &every {
            let name = command["name"].as_str().unwrap();
            let run_with = if effect(command).starts_with("reads") {
                "command_read"
            } else if own.iter().any(|t| t["name"] == name) {
                name
            } else {
                "command_change"
            };
            let relayed = json!({ "command": name, "arguments": wrong });
            let forwarded =
                (set.forward.iter()).any(|it| name.starts_with(&format!("{}_", it.area)));
            if forwarded {
                let refused = error_of(&call(node.address, &path, run_with, relayed).await);
                if refused["code"] != "unknown_command" {
                    unreached.push(format!("{path} {name}: {run_with} answers {refused}"));
                }
                continue;
            }
            let mut routes = Vec::new();
            if run_with != name {
                routes.push((run_with, relayed));
            }
            if own.iter().any(|t| t["name"] == name) {
                routes.push((name, wrong.clone()));
            }
            for (tool, arguments) in routes {
                let refused = error_of(&call(node.address, &path, tool, arguments).await);
                let says = refused["message"].as_str().unwrap();
                if !says.starts_with("unknown arguments: no_such_argument") {
                    unreached.push(format!("{path} {name}: {tool} answers {refused}"));
                }
            }
            let query = json!({ "query": name });
            let found = call(node.address, &path, "command_search", query).await;
            let first = &found["structuredContent"]["commands"][0];
            if UNSEARCHED.contains(&name) {
                assert_ne!(
                    first["name"], name,
                    "it is searched now: take it off the list"
                );
            } else if first["name"] != name || first["run_with"] != run_with {
                unreached.push(format!("{path} {name}: command_search answers {first}"));
            }
        }
    }
    assert!(unreached.is_empty(), "{}", unreached.join("\n"));
}

/// How a call fails says whose failure it is: an argument the command does
/// not take is the command's error naming the fields it does take, through
/// a set's relay too; a command's failure is a tool result marked isError,
/// which the model reads; a tool the server does not have is a JSON-RPC
/// error (-32602).
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_call_is_a_tool_error_and_an_unknown_tool_a_protocol_error() {
    let Some((tmux, node)) = fresh_node("ahjo-protocol") else {
        return;
    };
    let address = node.address;
    let root = tmux.dir().to_str().unwrap();

    let wrong = json!({ "path": root, "depth": 2 });
    let refused = error_of(&call(address, "/mcp", "file_list", wrong.clone()).await);
    assert_eq!(refused["code"], "invalid_argument", "{refused}");
    let message = refused["message"].as_str().unwrap();
    assert!(message.contains("unknown arguments: depth"), "{message}");
    assert!(message.contains("accepted fields: path"), "{message}");
    // Arguments sent under another name are not dropped; what a request
    // carries besides them is let be, as MCP has it.
    for at in ["args", "input"] {
        let params = json!({ "name": "host_show", at: {} });
        let refused = rpc(address, "/mcp", "tools/call", params).await;
        assert_eq!(refused["error"]["code"], -32602, "{at}: {refused}");
        let params = json!({ "name": "host_show", "arguments": {}, at: {} });
        let taken = rpc(address, "/mcp", "tools/call", params).await;
        assert_eq!(taken["result"]["isError"], false, "{at}: {taken}");
    }
    let mark = json!({ "after": { "index": "", "change": 0, "depth": 2 } });
    let refused_mark = error_of(&call(address, "/mcp", "brain_sync", mark).await);
    let message = refused_mark["message"].as_str().unwrap();
    assert!(
        message.contains("unknown arguments: after.depth"),
        "{message}"
    );
    let read = json!({ "command": "file_list", "arguments": wrong });
    let relayed = error_of(&call(address, "/mcp/assistant", "command_read", read).await);
    assert_eq!(relayed, refused);
    let stray = json!({ "command": "file_list", "path": root });
    let refused = error_of(&call(address, "/mcp/assistant", "command_read", stray).await);
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("accepted fields: command, arguments"),
        "{refused}"
    );

    let missing = json!({ "path": format!("{root}/not-there") });
    let failed = error_of(&call(address, "/mcp", "file_read", missing).await);
    assert!(
        failed["code"].is_string() && failed["message"].is_string(),
        "{failed}"
    );

    for path in ["/mcp", "/mcp/files", "/mcp/muse", "/mcp/assistant"] {
        let params = json!({ "name": "file_shred", "arguments": {} });
        let answer = rpc(address, path, "tools/call", params).await;
        assert!(answer.get("result").is_none(), "{path}: {answer}");
        assert_eq!(answer["error"]["code"], -32602, "{path}: {answer}");
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Unknown tool: file_shred"),
            "{path}: {answer}"
        );
    }
}

/// ChatGPT keeps the tool list it last loaded, so a renamed tool is called
/// by its old name: directly or through `command_read`, it answers as the new
/// one, and only the new one is listed (ahjo-oec0).
#[tokio::test(flavor = "multi_thread")]
async fn a_renamed_connector_tool_answers_to_its_old_name() {
    let Some((_tmux, node)) = fresh_node("ahjo-renamed") else {
        return;
    };
    for set in ahjo::TOOL_SETS {
        let path = format!("/mcp/{}", set.name);
        let listed = list(node.address, &path).await;
        for renamed in set.renamed {
            assert!(
                listed.iter().all(|tool| tool["name"] != renamed.was),
                "{path} lists {}",
                renamed.was
            );
        }
        let old = call(node.address, &path, "overview_show", json!({})).await;
        assert_ne!(old["isError"], true, "{path}: {old}");
        assert!(
            old["structuredContent"]["attention"].is_object(),
            "{path}: {old}"
        );
        let relayed = json!({ "command": "overview_show" });
        let relayed = call(node.address, &path, "command_read", relayed).await;
        assert_ne!(relayed["isError"], true, "{path}: {relayed}");

        // The three that reach the rest, by the names chats still hold.
        let query = json!({ "query": "host_show" });
        let found = call(node.address, &path, "swarm_search", query).await;
        let first = &found["structuredContent"]["commands"][0];
        assert_eq!(first["name"], "host_show", "{path}: {found}");
        let read = json!({ "command": "area_list" });
        let read = call(node.address, &path, "swarm_read", read).await;
        assert_ne!(read["isError"], true, "{path}: {read}");
        let change = json!({ "command": "area_list" });
        let refused = error_of(&call(node.address, &path, "swarm_change", change).await);
        assert_eq!(refused["code"], "read_only", "{path}: {refused}");
    }
}

/// Every name a connector has listed keeps answering, as itself or under
/// its new name. A new tool's name goes into the list; taking one out of it
/// breaks the chats that still have it.
#[test]
fn every_published_connector_name_still_answers() {
    let published: Vec<&str> = include_str!("connector_names.txt")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    for set in ahjo::TOOL_SETS {
        for name in &published {
            assert!(
                set.tools.contains(name)
                    || set.unlisted.contains(name)
                    || set.renamed.iter().any(|r| r.was == *name),
                "{} no longer answers {name}: name it in CONNECTOR_UNLISTED or CONNECTOR_RENAMED",
                set.name
            );
        }
        for tool in set.tools {
            assert!(
                published.contains(tool),
                "{tool} is not in bin/ahjo/tests/connector_names.txt: add it"
            );
        }
    }
}

/// A stand-in for the brain's MCP bridge: it lists [`bridge_tools`],
/// answers `search` with a result built from its arguments and refuses
/// `edit_page` with a JSON-RPC error of its own, as the bridge does. Each
/// message it took is sent on.
async fn fake_bridge() -> (
    SocketAddr,
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<Value>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (took, taken) = tokio::sync::mpsc::unbounded_channel();
    let serving = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let took = took.clone();
            tokio::spawn(async move {
                let mut read = Vec::new();
                let mut buffer = [0u8; 4096];
                let message: Value = loop {
                    let n = stream.read(&mut buffer).await.unwrap();
                    assert!(n > 0, "the request ended early");
                    read.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&read).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    assert!(head.starts_with("POST /mcp "), "{head}");
                    let length: usize = head
                        .lines()
                        .find_map(|l| {
                            let (name, value) = l.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse().unwrap())
                        })
                        .unwrap();
                    if body.len() >= length {
                        break serde_json::from_str(body).unwrap();
                    }
                };
                let params = &message["params"];
                let result = match (message["method"].as_str().unwrap(), params["name"].as_str()) {
                    ("tools/list", _) => {
                        // Like Ahjo Brain's server, it says its old names when asked.
                        let mut listed = json!({ "tools": bridge_tools() });
                        if params["_meta"]["ahjo/renamed"] == true {
                            listed["_meta"] = json!({ "ahjo/renamed": { "find": "search", "write": "brain_write", "show": "guide" } });
                        }
                        json!({ "result": listed })
                    }
                    ("tools/call", Some("search")) => {
                        let found = json!({ "results": [{ "slug": "kept", "query": params["arguments"]["query"] }] });
                        json!({ "result": {
                            "content": [{ "type": "text", "text": found.to_string() }],
                            "structuredContent": found,
                        } })
                    }
                    ("tools/call", Some("brain_write")) => {
                        let wrote = json!({ "wrote": params["arguments"]["slug"] });
                        json!({ "result": {
                            "content": [{ "type": "text", "text": wrote.to_string() }],
                            "structuredContent": wrote,
                        } })
                    }
                    // A tool's error that says so in both copies.
                    ("tools/call", Some("guide")) => {
                        let why = json!({ "error": "no such page" });
                        json!({ "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": why.to_string() }],
                            "structuredContent": why,
                        } })
                    }
                    ("tools/call", Some("edit_page")) => json!({ "error": {
                        "code": -32000,
                        "message": "the page changed since base",
                        "data": { "error": "the page changed since base", "current": "abc123" },
                    } }),
                    _ => json!({ "error": { "code": -32601, "message": "not here" } }),
                };
                took.send(message.clone()).unwrap();
                if params["name"] == "guarded" {
                    // A transport refusal, as the bridge's own token gives.
                    let body = r#"{"error":"unauthorized"}"#;
                    let response = format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                    return;
                }
                let mut answer = json!({ "jsonrpc": "2.0", "id": message["id"] });
                answer
                    .as_object_mut()
                    .unwrap()
                    .extend(result.as_object().unwrap().clone());
                let body = answer.to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            });
        }
    });
    (address, serving, taken)
}

/// The tools the stand-in bridge lists, shaped as the brain's are.
fn bridge_tools() -> Value {
    json!([
        {
            "name": "search",
            "title": "Search",
            "description": "Search the company brain.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["query"],
                "properties": { "query": { "type": "string", "description": "What to find." } },
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "edit_page",
            "title": "Edit Page",
            "description": "Fix a brain page.",
            "inputSchema": {
                "type": "object",
                "required": ["slug", "base"],
                "properties": { "slug": { "type": "string" }, "base": { "type": "string" } },
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
        },
        {
            "name": "guarded",
            "description": "A tool the bridge refuses at its door.",
            "inputSchema": { "type": "object" },
        },
        {
            "name": "guide",
            "description": "A tool that says what it answers.",
            "inputSchema": { "type": "object" },
            "outputSchema": { "type": "object" },
        },
        // Swarm's own brain area has a command of this name.
        {
            "name": "brain_write",
            "description": "Write a brain page.",
            "inputSchema": { "type": "object", "properties": { "slug": { "type": "string" } } },
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
        },
    ])
}

/// The assistant set's brain is the brain's own (ctx-rxi): it lists the
/// bridge's tools as the bridge lists them, after its own, and none of the
/// brain area's commands, which its relays do not run either; a call
/// reaches the bridge with its arguments as given and comes back as the
/// bridge answered, its JSON-RPC error included. When the bridge stops
/// answering, the set keeps its tools and a call says so as the tool's
/// error; a set whose bridge never answered says so too. A tool's output
/// schema is listed when the client asks, as Ahjo's own are.
#[tokio::test(flavor = "multi_thread")]
async fn the_assistant_set_forwards_the_brains_own_tools() {
    let (bridge, serving, mut taken) = fake_bridge().await;
    let config = format!(
        "[brain]\nbridge = \"http://{bridge}/mcp\"\n[node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n"
    );
    let Some((_tmux, node)) = fresh_node_with("ahjo-forward", &config) else {
        return;
    };
    let address = node.address;

    let listed = rpc(address, "/mcp/assistant", "tools/list", json!({})).await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    let ahjo = ahjo::ASSISTANT.tools.len();
    // Those the set names, as the bridge lists them, `guide` by its old name
    // `show`, as the brain's tools are after their rename; the others by search.
    let listed_of_theirs = || {
        let mut theirs = bridge_tools();
        let named = ahjo::ASSISTANT.forward[0].lists.unwrap();
        (theirs.as_array_mut().unwrap())
            .retain(|tool| tool["name"] == "guide" || named.iter().any(|&n| tool["name"] == n));
        assert_eq!(theirs.as_array().unwrap().len(), 2);
        theirs
    };
    let mut unasked = listed_of_theirs();
    for tool in unasked.as_array_mut().unwrap() {
        tool.as_object_mut().unwrap().remove("outputSchema");
    }
    assert_eq!(Value::from(tools[ahjo..].to_vec()), unasked);
    let asked = json!({ "_meta": { "ahjo/outputs": true } });
    let asked = rpc(address, "/mcp/assistant", "tools/list", asked).await;
    let tools = asked["result"]["tools"].as_array().unwrap();
    assert_eq!(Value::from(tools[ahjo..].to_vec()), listed_of_theirs());
    for set in ["/mcp/assistant", "/mcp/muse"] {
        for tool in list(address, set).await {
            let name = tool["name"].as_str().unwrap();
            let is_swarms = name.starts_with("brain_") && name != "brain_write";
            assert!(!is_swarms, "{set} lists {name}");
        }
    }

    let found = call(
        address,
        "/mcp/assistant",
        "search",
        json!({ "query": "lake ice" }),
    )
    .await;
    assert_eq!(
        found["structuredContent"]["results"][0]["query"], "lake ice",
        "{found}"
    );
    assert_eq!(found["content"][0]["type"], "text");
    let mut forwarded = None;
    while let Ok(message) = taken.try_recv() {
        if message["method"] == "tools/call" {
            forwarded = Some(message);
        }
    }
    assert_eq!(
        forwarded.unwrap()["params"],
        json!({ "name": "search", "arguments": { "query": "lake ice" } })
    );

    // A tool's old name, which no list holds, reaches it under its name now.
    let query = json!({ "query": "lake ice" });
    let same = call(address, "/mcp/assistant", "find", query.clone()).await;
    assert_eq!(same, found);
    let relayed = json!({ "command": "find", "arguments": query });
    let same = call(address, "/mcp/assistant", "command_read", relayed).await;
    assert_eq!(same, found);
    for set in ["/mcp/assistant", "/mcp/muse"] {
        let listed = list(address, set).await;
        assert!(listed.iter().all(|tool| tool["name"] != "find"), "{set}");
    }

    let params = json!({ "name": "edit_page", "arguments": { "slug": "x", "base": "old" } });
    let refused = rpc(address, "/mcp/assistant", "tools/call", params).await;
    assert_eq!(
        refused["error"],
        json!({
            "code": -32000,
            "message": "the page changed since base",
            "data": { "error": "the page changed since base", "current": "abc123" },
        })
    );

    // Through the chats' door each is recorded with the size of its answer,
    // the one the bridge refused too.
    let door = node.door();
    let query = json!({ "query": "lake ice" });
    let found = call(door, "/mcp/assistant", "search", query).await;
    let edit = json!({ "slug": "x", "base": "old" });
    let params = json!({ "name": "edit_page", "arguments": edit });
    let refused = rpc(door, "/mcp/assistant", "tools/call", params).await;
    let direct = found.clone();
    let record = files_named(node.home(), "connector-calls.jsonl");
    let lines: Vec<Value> = std::fs::read_to_string(&record[0])
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let sizes: Vec<_> = lines
        .iter()
        .map(|line| {
            (
                line["tool"].as_str().unwrap(),
                line["answer_bytes"].as_u64(),
            )
        })
        .collect();
    let sent = |answer: &Value| Some(answer.to_string().len() as u64);
    let found = json!({ "jsonrpc": "2.0", "id": 1, "result": found });
    assert_eq!(
        sizes,
        [("search", sent(&found)), ("edit_page", sent(&refused))]
    );

    // Found among Swarm's commands and run through the relays as what the
    // bridge says each is, with the bridge's own answers; recorded as the
    // relay that was called, by the name the chat gave it.
    let found = async |query: &str| {
        let query = json!({ "query": query });
        let found = call(door, "/mcp/assistant", "command_search", query).await;
        found["structuredContent"]["commands"][0].clone()
    };
    let read = found("search the brain").await;
    assert_eq!(read["name"], "search", "{read}");
    assert_eq!(read["run_with"], "command_read", "{read}");
    assert_eq!(read["input_schema"]["required"], json!(["query"]), "{read}");
    let write = found("edit_page").await;
    assert_eq!(write["does"], "writes", "{write}");
    assert_eq!(write["run_with"], "command_change", "{write}");
    let key = &write["input_schema"]["properties"]["idempotency_key"];
    assert!(key.is_object(), "{write}");
    let run = async |relay: &str, command: &str, arguments: Value| {
        let params = json!({ "command": command, "arguments": arguments });
        let params = json!({ "name": relay, "arguments": params });
        rpc(door, "/mcp/assistant", "tools/call", params).await
    };
    let relayed = run("swarm_read", "search", json!({ "query": "lake ice" })).await;
    assert_eq!(relayed["result"], direct, "{relayed}");
    let edit = json!({ "slug": "x", "base": "old" });
    let not_read = run("command_read", "edit_page", edit.clone()).await;
    let not_read = error_of(&not_read["result"]);
    assert_eq!(not_read["code"], "not_read_only", "{not_read}");
    let not_change = run("command_change", "search", json!({ "query": "x" })).await;
    let not_change = error_of(&not_change["result"]);
    assert_eq!(not_change["code"], "read_only", "{not_change}");
    let through = run("command_change", "edit_page", edit).await;
    assert_eq!(through["error"], refused["error"], "{through}");
    // The bridge's tool, not Swarm's command of that name; and one retried
    // by its other name is done once.
    let write = found("brain_write").await;
    assert_eq!(write["name"], "brain_write", "{write}");
    assert!(
        write["input_schema"]["properties"]["slug"].is_object(),
        "{write}"
    );
    while taken.try_recv().is_ok() {}
    // The brain is told which chat calls, by Swarm's word and not the chat's.
    let mut named = |tool: &str| {
        let mut told = Vec::new();
        while let Ok(message) = taken.try_recv() {
            if message["method"] == "tools/call" {
                assert_eq!(message["params"]["name"], tool, "{message}");
                told.push(message["params"]["_meta"]["ahjo/chat"].clone());
            }
        }
        told
    };
    let query = json!({ "query": "lake ice" });
    let forged = json!({ "name": "search", "arguments": query,
        "_meta": { "ahjo/chat": "someone else" } });
    rpc_as(
        door,
        "/mcp/assistant",
        "openai-mcp/1.0.0",
        "tools/call",
        forged,
    )
    .await;
    assert_eq!(named("search"), ["ChatGPT"]);
    let query = json!({ "command": "search", "arguments": { "query": "lake ice" } });
    call(door, "/mcp/assistant", "command_read", query).await;
    let nameless = "a client of the assistant connector";
    assert_eq!(named("search"), [nameless]);
    let mut answers = Vec::new();
    for name in ["write", "brain_write"] {
        let write = json!({ "command": name, "arguments": { "slug": "ice" },
            "idempotency_key": "once" });
        answers.push(call(door, "/mcp/assistant", "command_change", write).await);
    }
    assert_eq!(answers[0]["structuredContent"]["wrote"], "ice");
    assert_eq!(
        answers[1]["structuredContent"], answers[0]["structuredContent"],
        "{answers:?}"
    );
    assert_eq!(named("brain_write"), [nameless]);
    let stray = json!({ "command": "search", "query": "x" });
    let stray = error_of(&call(door, "/mcp/assistant", "command_read", stray).await);
    assert_eq!(stray["code"], "invalid_argument", "{stray}");
    let lines: Vec<Value> = std::fs::read_to_string(&record[0])
        .unwrap()
        .lines()
        .skip(2)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let tools: Vec<&str> = lines.iter().map(|l| l["tool"].as_str().unwrap()).collect();
    assert_eq!(
        tools,
        [
            "command_search",
            "command_search",
            "swarm_read",
            "command_read",
            "command_change",
            "command_change",
            "command_search",
            "search",
            "command_read",
            "command_change",
            "command_change",
            "command_read",
        ]
    );

    // A refusal that is not a JSON-RPC answer says the bridge's status.
    let failed = error_of(&call(address, "/mcp/assistant", "guarded", json!({})).await);
    assert_eq!(failed["code"], "unavailable", "{failed}");
    assert!(
        failed["message"].as_str().unwrap().contains("401"),
        "{failed}"
    );

    // The 2026-07-28 era gets the same result, as its envelope says.
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let params = json!({ "name": "search", "arguments": { "query": "ice" }, "_meta": meta });
    let modern = rpc(address, "/mcp/assistant", "tools/call", params).await;
    assert_eq!(modern["result"]["resultType"], "complete", "{modern}");
    assert_eq!(
        modern["result"]["structuredContent"]["results"][0]["query"], "ice",
        "{modern}"
    );

    for set in ["/mcp/assistant", "/mcp/muse"] {
        let search = json!({ "query": "brain_search" });
        let found = call(address, set, "command_search", search).await;
        let names: Vec<&Value> = found["structuredContent"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| &c["name"])
            .collect();
        assert!(
            !names
                .iter()
                .any(|n| n.as_str().unwrap().starts_with("brain_") && *n != "brain_write"),
            "{set}: {names:?}"
        );
        let read = json!({ "command": "brain_search", "arguments": { "query": "lake" } });
        let refused = error_of(&call(address, set, "command_read", read).await);
        assert_eq!(refused["code"], "unknown_command", "{set}: {refused}");
        let params = json!({ "name": "brain_search", "arguments": { "query": "lake" } });
        let answer = rpc(address, set, "tools/call", params).await;
        assert_eq!(answer["error"]["code"], -32602, "{set}: {answer}");
    }

    serving.abort();
    let _ = serving.await;
    let kept = rpc(address, "/mcp/assistant", "tools/list", json!({})).await;
    assert_eq!(kept["result"]["tools"], listed["result"]["tools"]);
    // Its last list is searched still, and a relayed call says it is gone.
    let query = json!({ "query": "edit_page" });
    let found = call(address, "/mcp/assistant", "command_search", query).await;
    let first = &found["structuredContent"]["commands"][0];
    assert_eq!(first["name"], "edit_page", "{found}");
    let read = json!({ "command": "search", "arguments": { "query": "x" } });
    let failed = error_of(&call(address, "/mcp/assistant", "command_read", read).await);
    assert_eq!(failed["code"], "unreachable", "{failed}");
    let failed =
        error_of(&call(address, "/mcp/assistant", "search", json!({ "query": "x" })).await);
    assert_eq!(failed["code"], "unreachable", "{failed}");
    let message = failed["message"].as_str().unwrap();
    assert!(
        message.starts_with(&format!(
            "the brain's MCP bridge at http://{bridge}/mcp did not answer"
        )),
        "{message}"
    );

    // A bridge that never answered: no tools of its to list, and a call
    // that may be one of them says the bridge did not answer.
    let config = format!("[brain]\nbridge = \"http://{bridge}/mcp\"\n");
    let Some((_tmux, never)) = fresh_node_with("ahjo-forward-never", &config) else {
        return;
    };
    let tools = list(never.address, "/mcp/assistant").await;
    assert_eq!(tools.len(), ahjo::ASSISTANT.tools.len());
    let failed = error_of(&call(never.address, "/mcp/assistant", "search", json!({})).await);
    assert_eq!(failed["code"], "unreachable", "{failed}");
    // A search still finds Swarm's commands, and says what it left out.
    let query = json!({ "query": "close a ticket" });
    let found = call(never.address, "/mcp/assistant", "command_search", query).await;
    let found = &found["structuredContent"];
    assert_eq!(found["commands"][0]["name"], "issue_edit", "{found}");
    let hint = found["hint"].as_str().unwrap();
    assert!(hint.contains("brain tools could not be searched"), "{hint}");
}

/// `command` as a chat runs it, through `command_change` of `set`.
async fn change(door: std::net::SocketAddr, set: &str, command: &str, arguments: Value) -> Value {
    let args = json!({ "command": command, "arguments": arguments });
    call(door, set, "command_change", args).await
}

/// The id of a copy of `file` into `to` that this machine began on the
/// node's own door and that could go on: it met a file of its name there,
/// now gone.
async fn begun_copy(node: &Node, file: &std::path::Path, to: &std::path::Path) -> String {
    let taken = to.join(file.file_name().unwrap());
    std::fs::write(&taken, "in the way").unwrap();
    let copy = json!({ "path": file, "to": to });
    let failed = change(node.address, "/mcp/assistant", "file_copy", copy).await;
    std::fs::remove_file(&taken).unwrap();
    let said = error_of(&failed)["message"].as_str().unwrap().to_owned();
    let id = said.split("file resume ").nth(1).expect(&said);
    id.split_whitespace().next().unwrap().to_owned()
}

/// Whether a file with just this `content` is in `folder` or below it,
/// under any name: a copy that did not end can leave one.
fn holds(folder: &std::path::Path, content: &str) -> bool {
    std::fs::read_dir(folder).unwrap().any(|entry| {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            holds(&entry.path(), content)
        } else {
            std::fs::read(entry.path()).unwrap() == content.as_bytes()
        }
    })
}

/// A node that serves its home, which holds its own folder, with `files`
/// as its `[files]` section.
fn node_at_home(tmux: &Server, files: &str) -> Node {
    let config = tmux.dir().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[terminals]\nsocket = {:?}\n[node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n\
             [files]\n{files}",
            tmux.socket_path()
        ),
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ahjo"));
    command.args(["serve", "--config"]).arg(&config);
    Node::start(&mut command, "127.0.0.1:0".parse().unwrap())
}

/// The record of the chats' calls is kept from them on every node
/// (ahjo-sjwo): by its own path, through a link, or with the folder that
/// holds it, also when the config, which a chat may write, serves that
/// folder. The files beside it a chat reads and writes, and this machine's
/// agents reach the record too.
#[tokio::test(flavor = "multi_thread")]
async fn the_record_of_the_chats_calls_is_kept_from_them_on_every_node() {
    let Some(tmux) = Server::start_in("ahjo-record") else {
        return;
    };
    for files in [
        "",
        "withheld_from_connectors = [\"~/.config\"]\nserved_to_connectors = [\"~/.config/ahjo\"]\n",
    ] {
        let node = node_at_home(&tmux, files);
        let door = node.door();
        let home = json!({ "path": node.home() });
        let first = call(door, "/mcp/assistant", "file_list", home).await;
        assert_eq!(first["isError"], false, "{first}");
        let record = files_named(node.home(), "connector-calls.jsonl").remove(0);
        let folder = record.parent().unwrap();
        assert!(folder.ends_with(".config/ahjo"), "{folder:?}");
        let link = node.home().join("calls");
        std::os::unix::fs::symlink(&record, &link).unwrap();
        let other = node.home().join("other.jsonl");
        std::fs::write(&other, "{}\n").unwrap();
        let gone = node.home().join("gone");
        let settings = folder.join("settings.toml");
        std::fs::write(&settings, "open\n").unwrap();

        let refused = [
            ("file_read", json!({ "path": record })),
            ("file_read", json!({ "path": link })),
            ("file_write", json!({ "path": record, "text": "x" })),
            ("file_write", json!({ "path": link, "text": "x" })),
            ("file_delete", json!({ "path": record })),
            ("file_move", json!({ "path": record, "to": gone })),
            ("file_move", json!({ "path": other, "to": record })),
            ("file_delete", json!({ "path": folder })),
            ("file_move", json!({ "path": folder, "to": gone })),
        ];
        let calls = refused.len();
        for (tool, args) in refused {
            let answer = call(door, "/mcp/assistant", tool, args.clone()).await;
            let code = error_of(&answer)["code"].clone();
            assert_eq!(code, "withheld", "{files} {tool} {args}: {answer}");
        }
        let list = json!({ "path": folder });
        let listed = call(door, "/mcp/assistant", "file_list", list).await;
        assert!(!listed.to_string().contains("connector-calls"), "{listed}");
        assert!(listed.to_string().contains("settings.toml"), "{listed}");
        // It stands as it was: a line for every call, the two lists too.
        let lines = std::fs::read_to_string(&record).unwrap().lines().count();
        assert_eq!(lines, calls + 2);

        let new = json!({ "path": folder.join("new.toml"), "text": "x" });
        for (at, tool, args) in [
            (door, "file_read", json!({ "path": settings })),
            (door, "file_write", new),
            (node.address, "file_read", json!({ "path": record })),
        ] {
            let served = call(at, "/mcp/assistant", tool, args.clone()).await;
            assert_eq!(served["isError"], false, "{files} {tool} {args}: {served}");
        }
    }
}

/// What the door knows of its clients (`connector-clients`) is given to no
/// chat by a file command, by its own path, a link or the folder that holds
/// it, whatever the config serves; nor may one write there, where a name
/// would hide that a client is new. This machine's own calls reach it.
#[tokio::test(flavor = "multi_thread")]
async fn no_chat_is_given_or_changes_what_the_door_knows_of_its_clients() {
    let Some(tmux) = Server::start_in("ahjo-clients") else {
        return;
    };
    let node = node_at_home(
        &tmux,
        "withheld_from_connectors = [\"~/.config\"]\nserved_to_connectors = [\"~/.config/ahjo\"]\n",
    );
    let door = node.door();
    let folder = node.home().join(".config/ahjo");
    let clients = folder.join("connector-clients");
    let link = node.home().join("clients");
    let other = node.home().join("other");
    let copies = node.home().join("copies");
    std::fs::create_dir(&copies).unwrap();
    std::fs::write(&other, "x").unwrap();
    let refused = async |tool: &str, args: Value| {
        let answer = call(door, "/mcp/assistant", tool, args.clone()).await;
        let code = error_of(&answer)["code"].clone();
        assert_eq!(code, "withheld", "{tool} {args}: {answer}");
    };
    // The first message through the door makes it.
    refused("file_write", json!({ "path": clients, "text": "mine" })).await;
    refused("file_move", json!({ "path": other, "to": clients })).await;
    let known = std::fs::read_to_string(&clients).unwrap();
    assert!(known.starts_with("set=assistant agent="), "{known}");
    std::os::unix::fs::symlink(&clients, &link).unwrap();
    // One beside it, which a chat may read: the listings below do look here.
    std::fs::write(folder.join("connector-notes"), "set=assistant\n").unwrap();
    for path in [&clients, &link] {
        refused("file_read", json!({ "path": path })).await;
        refused("file_write", json!({ "path": path, "text": "x" })).await;
        let copy = json!({ "path": path, "to": copies });
        let copied = change(door, "/mcp/assistant", "file_copy", copy).await;
        assert_eq!(copied["isError"], true, "{copied}");
    }
    let whole = json!({ "path": folder, "to": copies });
    let copied = change(door, "/mcp/assistant", "file_copy", whole).await;
    assert_eq!(copied["isError"], true, "{copied}");
    for (tool, args) in [
        (
            "file_move",
            json!({ "path": clients, "to": copies.join("p") }),
        ),
        ("file_delete", json!({ "path": clients })),
        (
            "file_move",
            json!({ "path": folder, "to": copies.join("f") }),
        ),
    ] {
        refused(tool, args).await;
    }
    for (command, arguments) in [
        ("file_list", json!({ "path": folder })),
        (
            "file_search",
            json!({ "path": folder, "query": "set=assistant" }),
        ),
        (
            "file_search_paths",
            json!({ "query": "connector-", "under": folder }),
        ),
    ] {
        let read = json!({ "command": command, "arguments": arguments });
        let answer = call(door, "/mcp/assistant", "command_read", read).await;
        let answer = answer.to_string();
        assert!(answer.contains("connector-notes"), "{command}: {answer}");
        assert!(!answer.contains("connector-clients"), "{command}: {answer}");
        assert!(!answer.contains(known.trim_end()), "{command}: {answer}");
    }
    let stat = json!({ "command": "file_stat", "arguments": { "paths": [clients, link] } });
    let stat = call(door, "/mcp/assistant", "command_read", stat).await;
    let times = &stat["structuredContent"]["times"];
    assert_eq!(times, &json!([null, null]), "{stat}");
    assert_eq!(files_named(&copies, "connector-clients").len(), 0);
    assert_eq!(std::fs::read_to_string(&clients).unwrap(), known);
    let own = call(
        node.address,
        "/mcp/assistant",
        "file_read",
        json!({ "path": clients }),
    )
    .await;
    assert_eq!(own["isError"], false, "{own}");
}

/// A harness's settings are given whole to this machine's callers. A chat has
/// what may be a secret in them hidden, keeps it by giving back what stands
/// for it, and writes that nowhere else.
#[tokio::test(flavor = "multi_thread")]
async fn a_value_that_may_be_a_secret_is_hidden_from_chats_alone() {
    let Some(tmux) = Server::start_in("ahjo-hidden") else {
        return;
    };
    let dir = tmux.dir().to_owned();
    let file = dir.join(".claude/settings.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let hook = json!({ "type": "command", "command": "curl -u me:wren x" });
    let written = json!({ "env": { "PLACE": "wren" }, "hooks": { "Stop": [{ "hooks": [hook] }] } });
    std::fs::write(&file, written.to_string()).unwrap();
    let more = format!(
        "[node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n[harness]\nhome = {dir:?}\npath = []\n"
    );
    let (_tmux, node) = node_on(tmux, &more);
    let (own, door) = (node.address, node.door());
    let asked = json!({ "command": "harness_show_shape", "arguments": { "dir": dir } });
    let all = call(own, "/mcp/assistant", "command_read", asked.clone()).await;
    let some = call(door, "/mcp/assistant", "command_read", asked).await;
    assert!(all.to_string().contains("curl -u me:wren x"), "{all}");
    assert_eq!(some["isError"], false, "{some}");
    assert!(!some.to_string().contains("wren"), "{some}");
    let shape = &some["structuredContent"];
    let settings = shape["settings"].as_array().unwrap();
    let place = settings.iter().find(|s| s["key"] == "env.PLACE").unwrap();
    let place = place["value"].as_str().unwrap().to_owned();
    let set = |key: &str, value: &str| json!({ "harness": "claude", "file": file, "key": key, "value": value });
    let kept = set("env.PLACE", &place);
    let kept = change(door, "/mcp/assistant", "harness_edit_setting", kept).await;
    assert_eq!(kept["isError"], false, "{kept}");
    let moved = set("env.OTHER", &place);
    let moved = change(door, "/mcp/assistant", "harness_edit_setting", moved).await;
    assert_eq!(error_of(&moved)["code"], "harness_stale", "{moved}");
    let edit = json!({ "harness": "claude", "file": file, "event": "Stop", "group": 0, "index": 0,
                       "was": shape["hooks"][0]["run"], "new_timeout": 5 });
    let edited = change(door, "/mcp/assistant", "harness_edit_hook", edit).await;
    assert_eq!(edited["isError"], false, "{edited}");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved["env"], json!({ "PLACE": "wren" }));
    let hook = &saved["hooks"]["Stop"][0]["hooks"][0];
    assert_eq!(hook["command"], "curl -u me:wren x");
    assert_eq!(hook["timeout"], 5);
}

/// `[files] withheld_from_connectors` holds files and folders back from
/// chats alone (ahjo-insq): through the connectors' door a chat cannot
/// read, list, find, write, move or delete what is in them, through a link
/// or the harness either, and is not told they changed; a path named in
/// `served_to_connectors` it reads, unless it leads back into them. The
/// same calls on the node's own door, as this machine's agents make them,
/// reach it all. The files here hold no key, and the test looks only at
/// names and error codes.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_withheld_from_connectors_is_hidden_from_chats_alone() {
    let Some(tmux) = Server::start_in("ahjo-withheld") else {
        return;
    };
    let dir = tmux.dir().to_path_buf();
    let garden = dir.join("garden");
    // Not a dot-folder, as the real one is, so every walk enters it.
    let secrets = garden.join("secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    let placeholder = |p: &std::path::Path| std::fs::write(p, "placeholder\n").unwrap();
    placeholder(&secrets.join("voice.env"));
    placeholder(&secrets.join("handy.env"));
    placeholder(&secrets.join("old.env"));
    placeholder(&dir.join("creds.json"));
    // A folder a chat may copy but for the one file in it.
    let chest = dir.join("chest");
    std::fs::create_dir_all(&chest).unwrap();
    placeholder(&chest.join("shut.env"));
    std::fs::write(secrets.join("badge.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(garden.join("notes.md"), "open\n").unwrap();
    use std::os::unix::fs::symlink as link;
    link(&secrets, dir.join("keys")).unwrap();
    link(secrets.join("voice.env"), dir.join("voice.env")).unwrap();
    // Served, but it leads back to a withheld file.
    link(secrets.join("voice.env"), secrets.join("alias.env")).unwrap();
    // A project's skill with a guide, and a link into the withheld folder.
    let workshop = dir.join("workshop");
    let skill = workshop.join(".claude/skills/probe");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: probe\ndescription: A fixture skill.\n---\nDo the probe.\n",
    )
    .unwrap();
    placeholder(&skill.join("guide.md"));
    link(secrets.join("voice.env"), skill.join("key.env")).unwrap();
    // A skill that one with a withheld file keeps out by its name.
    let second = workshop.join(".claude/skills/second");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("SKILL.md"), "---\nname: hidden\n---\n").unwrap();
    // A withheld instruction file with a file it brings in, and one that
    // brings in; a withheld servers file that does not read.
    let own_notes = workshop.join("CLAUDE.local.md");
    let unread = workshop.join(".mcp.json");
    for (file, text) in [
        ("CLAUDE.md", "The workshop.\n"),
        ("CLAUDE.local.md", "@brought.md\n"),
        ("brought.md", "@further.md\n"),
        ("further.md", "Further.\n"),
        (".mcp.json", "{ wren"),
        (".claude/rules/quiet.md", "Quiet.\n"),
    ] {
        let file = workshop.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    // The project's settings, one file of them withheld.
    let settings = workshop.join(".claude/settings.json");
    let local = workshop.join(".claude/settings.local.json");
    let hook = |run: &str| json!({ "hooks": [{ "type": "command", "command": run }] });
    std::fs::write(
        &settings,
        json!({ "model": "open", "hooks": { "Stop": [hook("say open")] } }).to_string(),
    )
    .unwrap();
    std::fs::write(
        &local,
        json!({
            "env": { "PLACE": "wren" },
            "hooks": { "Stop": [hook("say wren")] },
            "claudeMdExcludes": ["**/rules/q*"],
            "skillOverrides": { "probe": "name-only" },
        })
        .to_string(),
    )
    .unwrap();
    // Withheld files that take the place of ones a chat may read: a Pi
    // skill's and Codex's user instructions.
    let pi_first = dir.join(".pi/agent/skills/first/SKILL.md");
    let codex_first = dir.join(".codex/AGENTS.override.md");
    for (file, text) in [
        (&pi_first, "---\nname: twice\ndescription: One.\n---\n"),
        (
            &dir.join(".pi/agent/skills/later/SKILL.md"),
            "---\nname: twice\ndescription: Two.\n---\n",
        ),
        (&codex_first, "First.\n"),
        (&dir.join(".codex/AGENTS.md"), "Later.\n"),
    ] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    // One whose being there is told by the project's trust.
    let codex_project = workshop.join(".codex/config.toml");
    std::fs::create_dir_all(workshop.join(".codex")).unwrap();
    std::fs::write(&codex_project, "model = \"wren\"\n").unwrap();
    let codex_config = dir.join(".codex/config.toml");
    std::fs::create_dir_all(dir.join(".codex")).unwrap();
    std::fs::write(&codex_config, "model = \"open\"\n").unwrap();
    // A skill whose folder is outside the files roots.
    let hidden = std::env::temp_dir().join(format!("ahjo-unserved-skill-{}", std::process::id()));
    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(
        hidden.join("SKILL.md"),
        "---\nname: hidden\ndescription: A fixture skill kept from chats.\n---\n",
    )
    .unwrap();
    link(&hidden, workshop.join(".claude/skills/hidden")).unwrap();
    // Git's account of the garden: a file renamed out of the folder.
    let git = |args: &[&str]| {
        let done = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-C"])
            .arg(&garden)
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "secrets/old.env"]);
    git(&["commit", "-qm", "old"]);
    git(&["mv", "secrets/old.env", "moved.env"]);
    let more = format!(
        "withheld_from_connectors = [{:?}, {:?}, {:?}, {:?}, {:?}, {:?}, {:?}, {:?}, {:?}, {:?}]\nserved_to_connectors = [{:?}, {:?}]\n\
         [node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n[harness]\nhome = {:?}\npath = []\n",
        secrets,
        dir.join("creds.json"),
        chest.join("shut.env"),
        local,
        own_notes,
        unread,
        codex_config,
        pi_first,
        codex_first,
        codex_project,
        secrets.join("handy.env"),
        secrets.join("alias.env"),
        dir,
    );
    let (_tmux, node) = node_on(tmux, &more);
    let door = node.door();
    let path = |p: &std::path::Path| p.to_string_lossy().into_owned();
    let voice = path(&secrets.join("voice.env"));
    let code = |result: &Value| {
        error_of(result)["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let names = |listing: &Value| -> Vec<String> {
        listing["structuredContent"]["entries"]
            .as_array()
            .map(|e| {
                e.iter()
                    .map(|e| e["name"].as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    let relay = |command: &str, arguments: Value| {
        (
            "command_read",
            json!({ "command": command, "arguments": arguments }),
        )
    };

    // The node's own door: this machine reaches it all.
    let own = node.address;
    let read = call(
        own,
        "/mcp/assistant",
        "file_list",
        json!({ "path": path(&secrets) }),
    )
    .await;
    assert_eq!(
        names(&read),
        ["alias.env", "badge.png", "handy.env", "voice.env"],
        "{read}"
    );
    for (tool, args) in [
        relay("file_stat", json!({ "paths": [voice] })),
        relay("harness_read", json!({ "path": voice })),
        (
            "file_read",
            json!({ "path": path(&dir.join("creds.json")) }),
        ),
    ] {
        let served = call(own, "/mcp/assistant", tool, args.clone()).await;
        assert_eq!(served["isError"], false, "own door {args}: {served}");
    }

    // Through the door, what is withheld and every way into it are
    // refused: by a link, through the harness, a served name that leads
    // back in, a single file, and a move or delete of a folder above it.
    for (tool, args) in [
        ("file_read", json!({ "path": voice })),
        ("file_read", json!({ "path": path(&dir.join("voice.env")) })),
        (
            "file_read",
            json!({ "path": path(&dir.join("keys/voice.env")) }),
        ),
        (
            "file_read",
            json!({ "path": path(&secrets.join("alias.env")) }),
        ),
        (
            "file_read",
            json!({ "path": path(&dir.join("creds.json")) }),
        ),
        relay("harness_read", json!({ "path": voice })),
        relay(
            "harness_read",
            json!({ "path": path(&dir.join("keys/voice.env")) }),
        ),
        relay(
            "harness_read",
            json!({ "path": path(&dir.join("creds.json")) }),
        ),
        ("file_list", json!({ "path": path(&secrets) })),
        ("file_list", json!({ "path": path(&dir.join("keys")) })),
        (
            "file_write",
            json!({ "path": path(&secrets.join("new.env")), "text": "x" }),
        ),
        ("file_delete", json!({ "path": voice })),
        (
            "file_move",
            json!({ "path": path(&garden), "to": path(&dir.join("garden2")) }),
        ),
        (
            "file_move",
            json!({ "path": path(&dir.join("keys")), "to": path(&dir.join("k2")) }),
        ),
        ("file_delete", json!({ "path": path(&garden) })),
        // Neither lists a withheld folder nor reads the harness in one
        // (ahjo-2vrb).
        relay("session_list_folders", json!({ "path": path(&secrets) })),
        relay(
            "session_list_folders",
            json!({ "path": path(&dir.join("keys")) }),
        ),
        relay("harness_show_shape", json!({ "dir": path(&secrets) })),
        relay(
            "harness_show_shape",
            json!({ "dir": path(&dir.join("keys")) }),
        ),
    ] {
        let refused = call(door, "/mcp/assistant", tool, args.clone()).await;
        assert_eq!(code(&refused), "withheld", "{tool} {args}: {refused}");
    }
    assert!(secrets.join("voice.env").exists(), "the delete was refused");
    assert!(!secrets.join("new.env").exists(), "the write was refused");
    assert!(garden.join("notes.md").exists(), "the move was refused");

    // Nor does a copy take it out: named itself, inside a folder that may be
    // copied, or as a copy this machine began and the chat goes on with. The
    // last two only the transfer's own task can refuse (ahjo-r68w).
    let out = dir.join("out");
    let back = dir.join("back");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::create_dir_all(&back).unwrap();
    let begun = begun_copy(&node, &secrets.join("voice.env"), &back).await;
    for (command, arguments) in [
        ("file_copy", json!({ "path": voice, "to": path(&out) })),
        (
            "file_copy",
            json!({ "path": path(&chest), "to": path(&out) }),
        ),
        ("file_resume", json!({ "id": begun })),
    ] {
        let refused = change(door, "/mcp/assistant", command, arguments).await;
        assert_eq!(refused["isError"], true, "{command}: {refused}");
    }
    assert!(!holds(&out, "placeholder\n"), "nothing withheld got out");
    assert!(!back.join("voice.env").exists(), "the resume was refused");
    let open = json!({ "path": path(&garden.join("notes.md")), "to": path(&out) });
    let copied = change(door, "/mcp/assistant", "file_copy", open).await;
    assert_eq!(copied["isError"], false, "{copied}");
    assert!(holds(&out, "open\n"));

    // A served file is read by its own path, and the harness reads what
    // Files serves.
    for (tool, args) in [
        (
            "file_read",
            json!({ "path": path(&secrets.join("handy.env")) }),
        ),
        relay(
            "harness_read",
            json!({ "path": path(&garden.join("notes.md")) }),
        ),
    ] {
        let served = call(door, "/mcp/assistant", tool, args.clone()).await;
        assert_eq!(served["isError"], false, "{args}: {served}");
    }

    // No listing shows what is withheld: a folder's, a find's, an images
    // list's, what changed, or git's account of the garden.
    let listed = |path: &std::path::Path| {
        let path = path.to_string_lossy().into_owned();
        async move { names(&call(door, "/mcp/assistant", "file_list", json!({ "path": path })).await) }
    };
    // Nor names a withheld folder among those it lists.
    let folders = call(
        door,
        "/mcp/assistant",
        "command_read",
        json!({ "command": "session_list_folders", "arguments": { "path": path(&dir) } }),
    )
    .await;
    let folders = folders["structuredContent"]["folders"].clone();
    assert!(folders.to_string().contains("garden"), "{folders}");
    assert!(!folders.to_string().contains("keys"), "{folders}");
    let shape = call(
        door,
        "/mcp/assistant",
        "command_read",
        json!({ "command": "harness_show_shape", "arguments": { "dir": path(&garden) } }),
    )
    .await;
    assert_eq!(shape["isError"], false, "{shape}");
    // What a withheld file gives the agent is left out, its name too, and
    // that something was is said; this machine's agents get it all.
    let asked = json!({ "command": "harness_show_shape", "arguments": { "dir": path(&workshop) } });
    let all = call(own, "/mcp/assistant", "command_read", asked.clone()).await;
    let some = call(door, "/mcp/assistant", "command_read", asked).await;
    let (all, text) = (all.to_string(), some.to_string());
    for shown in ["say open", "workshop/CLAUDE.md", "rules/quiet.md"] {
        assert!(text.contains(shown), "{shown} in {some}");
    }
    let hidden_skill = path(&workshop.join(".claude/skills/hidden"));
    for kept in [
        "say wren",
        "PLACE",
        "settings.local.json",
        "**/rules/q*",
        "listed by name only",
        "CLAUDE.local.md",
        "brought.md",
        "further.md",
        ".mcp.json does not read",
        ".mcp.json",
        hidden_skill.as_str(),
    ] {
        assert!(all.contains(kept), "{kept} in {all}");
        assert!(!text.contains(kept), "{kept} in {some}");
    }
    assert!(text.contains("not served to a chat"), "{some}");
    // Nor does the file whose place a withheld one takes say its name.
    for (harness, shown, kept) in [
        ("pi", "skills/later/SKILL.md", "skills/first"),
        ("codex", ".codex/AGENTS.md", "AGENTS.override.md"),
        ("codex", ".codex/AGENTS.md", "The project is not trusted"),
    ] {
        let asked = json!({ "command": "harness_show_shape",
                            "arguments": { "dir": path(&workshop), "harness": harness } });
        let all = call(own, "/mcp/assistant", "command_read", asked.clone()).await;
        let some = call(door, "/mcp/assistant", "command_read", asked).await;
        let (all, some) = (all.to_string(), some.to_string());
        assert!(all.contains(shown) && all.contains(kept), "{all}");
        assert!(some.contains(shown) && !some.contains(kept), "{some}");
        assert!(some.contains("not served to a chat"), "{some}");
    }
    // Nor does a server or a hook that is out by a withheld file.
    let codex_hooks = dir.join(".codex/hooks.json");
    let hooks = json!({ "hooks": { "Stop": [hook("say open")] } }).to_string();
    std::fs::write(&codex_hooks, &hooks).unwrap();
    let servers = json!({ "mcpServers": { "twice": { "command": "x" } } }).to_string();
    std::fs::write(&unread, &servers).unwrap();
    std::fs::write(dir.join(".claude.json"), &servers).unwrap();
    for (harness, shown, kept) in [
        ("claude", "twice", "server of the same name"),
        ("codex", "say open", "not trusted yet"),
    ] {
        let asked = json!({ "command": "harness_show_shape",
                            "arguments": { "dir": path(&workshop), "harness": harness } });
        let all = call(own, "/mcp/assistant", "command_read", asked.clone()).await;
        let some = call(door, "/mcp/assistant", "command_read", asked).await;
        let (all, some) = (all.to_string(), some.to_string());
        assert!(all.contains(shown) && all.contains(kept), "{all}");
        assert!(some.contains(shown) && !some.contains(kept), "{some}");
    }
    // Nor is a hook or a setting in one changed, and Codex keeps each hook's
    // switch in a file of its own, withheld here.
    for (harness, file, was) in [
        ("claude", &local, "say wren"),
        ("codex", &codex_hooks, "say open"),
    ] {
        let before = std::fs::read_to_string(file).unwrap();
        let at = json!({ "harness": harness, "file": file, "event": "Stop",
                         "group": 0, "index": 0, "was": was });
        let with = |more: Value| {
            let mut at = at.clone();
            let more = more.as_object().unwrap().clone();
            at.as_object_mut().unwrap().extend(more);
            at
        };
        let new = json!({ "harness": harness, "file": file, "event": "Stop", "command": "x" });
        for (command, arguments) in [
            ("harness_create_hook", new),
            ("harness_edit_hook", with(json!({ "new_command": "x" }))),
            ("harness_switch_hook", with(json!({ "on": false }))),
            ("harness_delete_hook", with(json!({}))),
        ] {
            let refused = change(door, "/mcp/assistant", command, arguments).await;
            assert_eq!(code(&refused), "withheld", "{command}: {refused}");
        }
        assert_eq!(std::fs::read_to_string(file).unwrap(), before);
    }
    for (harness, file) in [("claude", &local), ("codex", &codex_config)] {
        let before = std::fs::read_to_string(file).unwrap();
        let set = json!({ "harness": harness, "file": file, "key": "model", "value": "x" });
        let refused = change(door, "/mcp/assistant", "harness_edit_setting", set).await;
        assert_eq!(code(&refused), "withheld", "{refused}");
        assert_eq!(std::fs::read_to_string(file).unwrap(), before);
    }
    let open = json!({ "harness": "claude", "file": settings, "key": "model", "value": "x" });
    let hook = json!({ "harness": "claude", "file": settings, "event": "Stop", "command": "x" });
    for (command, arguments) in [
        ("harness_edit_setting", open),
        ("harness_create_hook", hook),
    ] {
        let changed = change(door, "/mcp/assistant", command, arguments).await;
        assert_eq!(changed["isError"], false, "{changed}");
    }
    // An empty matcher and a timeout of 0 get through, and take the hook's
    // own away.
    let timed = |more: Value| {
        let mut hook = json!({ "type": "command", "command": "y" });
        hook.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        hook
    };
    let group = json!({ "matcher": "Bash", "hooks": [timed(json!({ "timeout": 9 }))] });
    let served = workshop.join(".claude/settings.json");
    std::fs::write(
        &served,
        json!({ "hooks": { "PreToolUse": [group] } }).to_string(),
    )
    .unwrap();
    let edit = json!({ "harness": "claude", "file": served, "event": "PreToolUse", "group": 0,
                       "index": 0, "was": "y", "new_matcher": "", "new_timeout": 0 });
    let changed = change(door, "/mcp/assistant", "harness_edit_hook", edit).await;
    assert_eq!(changed["isError"], false, "{changed}");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&served).unwrap()).unwrap();
    assert_eq!(
        saved["hooks"]["PreToolUse"],
        json!([{ "hooks": [timed(json!({}))] }])
    );
    // A chat reads a skill and the names of its served files only.
    let read = call(
        door,
        "/mcp/assistant",
        "command_read",
        json!({ "command": "skill_read", "arguments": { "dir": path(&workshop), "name": "probe" } }),
    )
    .await;
    assert_eq!(read["isError"], false, "{read}");
    let found = &read["structuredContent"];
    assert!(
        found["text"].as_str().unwrap().contains("Do the probe."),
        "{read}"
    );
    assert_eq!(
        found["files"],
        json!([path(&skill.join("guide.md"))]),
        "{read}"
    );
    let refused = call(
        door,
        "/mcp/assistant",
        "command_read",
        json!({ "command": "skill_read", "arguments": { "dir": path(&secrets), "name": "probe" } }),
    )
    .await;
    assert_eq!(code(&refused), "withheld", "{refused}");
    let search = call(
        door,
        "/mcp/assistant",
        "command_read",
        json!({ "command": "skill_search", "arguments": { "dir": path(&workshop), "query": "fixture" } }),
    )
    .await;
    assert_eq!(
        search["structuredContent"]["skills"],
        json!([{ "name": "probe", "description": "A fixture skill." }]),
        "{search}"
    );
    let kept = call(
        door,
        "/mcp/assistant",
        "command_read",
        json!({ "command": "skill_read", "arguments": { "dir": path(&workshop), "name": "hidden" } }),
    )
    .await;
    assert_eq!(code(&kept), "harness_not_found", "{kept}");
    std::fs::remove_dir_all(&hidden).unwrap();
    let top = listed(&dir).await;
    assert!(top.contains(&"garden".to_owned()), "{top:?}");
    for hidden in ["keys", "voice.env", "creds.json"] {
        assert!(!top.contains(&hidden.to_owned()), "{hidden} in {top:?}");
    }
    assert_eq!(listed(&garden).await, [".git", "moved.env", "notes.md"]);
    let shown = |result: &Value| {
        let text = result.to_string();
        // Only names the test gave: no file's contents are printed. The
        // served handy.env may show; it is served.
        for withheld in ["voice.env", "creds.json", "old.env", "badge.png"] {
            assert!(!text.contains(withheld), "{withheld} shown");
        }
        assert_eq!(result["isError"], false, "a refusal is not a listing");
    };
    for (tool, args) in [
        ("file_search_paths", json!({ "query": "env" })),
        ("file_search_paths", json!({ "query": "creds" })),
        (
            "file_search_paths",
            json!({ "query": "voice", "under": path(&dir) }),
        ),
        (
            "file_search_paths",
            json!({ "query": "env", "under": path(&garden) }),
        ),
        (
            "file_search",
            json!({ "query": "placeholder", "path": path(&dir) }),
        ),
        ("file_list_images", json!({ "folder": path(&dir) })),
        relay("file_list_recent", json!({})),
        relay("file_list_changes", json!({ "path": path(&garden) })),
    ] {
        let result = call(door, "/mcp/assistant", tool, args.clone()).await;
        eprintln!("checked {tool} {args}");
        shown(&result);
    }
    // Git's rename is still shown, without where it came from.
    let changes = call(
        door,
        "/mcp/assistant",
        "command_read",
        json!({ "command": "file_list_changes", "arguments": { "path": path(&garden) } }),
    )
    .await;
    let files = changes["structuredContent"]["files"].as_array().unwrap();
    let moved = files
        .iter()
        .find(|f| f["path"].as_str().unwrap().ends_with("moved.env"))
        .expect("the rename is shown");
    assert_eq!(moved["state"], "R", "{changes}");
    assert_eq!(moved["renamed_from"], Value::Null, "{changes}");
    let stat = call(
        door,
        "/mcp/assistant",
        "command_read",
        json!({ "command": "file_stat", "arguments": { "paths": [voice] } }),
    )
    .await;
    assert_eq!(
        stat["structuredContent"]["times"][0],
        Value::Null,
        "stat: {stat}"
    );
}

/// A chat schedules a prompt through its connector (ahjo-ljqb): found by
/// its words, created paused with a key, read, edited from the version it
/// read and read back, its text marked and its audit naming the connector,
/// and nothing sent. A retry with the key makes no second one, a stale
/// edit is refused, and a change the set does not list is refused however
/// it is asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_schedules_a_paused_prompt_and_edits_it_from_what_it_read() {
    let Some(tmux) = Server::start_in("ahjo-chat-schedule") else {
        return;
    };
    tmux.new_session("probe-target", 80, 24);
    let more = "[node]\nconnectors = { listen = \"127.0.0.1:0\" }\n";
    let (_tmux, node) = node_on(tmux, more);
    let door = node.door();
    let set = "/mcp/assistant";
    let change =
        |command: &str, arguments: Value| json!({ "command": command, "arguments": arguments });

    let found = call(
        door,
        set,
        "command_search",
        json!({ "query": "create a scheduled prompt" }),
    )
    .await;
    let first = &found["structuredContent"]["commands"][0];
    assert_eq!(first["name"], "scheduled_create", "{found}");
    assert_eq!(first["run_with"], "command_change", "{found}");

    let create = json!({ "name": "mcp-probe", "prompt": "harmless probe", "sessions": ["probe-target"],
                         "every": 60, "paused": true, "by": "user", "idempotency_key": "probe-1" });
    let made = call(
        door,
        set,
        "command_change",
        change("scheduled_create", create.clone()),
    )
    .await;
    assert_eq!(made["isError"], false, "{made}");
    let again = call(
        door,
        set,
        "command_change",
        change("scheduled_create", create),
    )
    .await;
    assert_eq!(
        again["structuredContent"], made["structuredContent"],
        "a retry is the same call"
    );

    // A key given in both places is the relay's: the retry is the same call.
    let both = json!({ "command": "scheduled_create", "idempotency_key": "probe-2",
        "arguments": { "name": "mcp-probe-2", "prompt": "p", "sessions": ["probe-target"],
                       "every": 60, "paused": true, "idempotency_key": "probe-2" } });
    let first = call(door, set, "command_change", both.clone()).await;
    assert_eq!(first["isError"], false, "{first}");
    let retried = call(door, set, "command_change", both.clone()).await;
    assert_eq!(
        retried["structuredContent"], first["structuredContent"],
        "{retried}"
    );
    // Two that differ are refused: which of them is meant is the chat's to say.
    let mut differ = both;
    differ["idempotency_key"] = "probe-3".into();
    let refused = error_of(&call(door, set, "command_change", differ).await);
    assert_eq!(refused["code"], "invalid_argument", "{refused}");
    let shown = call(
        door,
        set,
        "command_read",
        change("scheduled_show", json!({ "id": "mcp-probe" })),
    )
    .await;
    let prompt = &shown["structuredContent"]["scheduled_prompt"];
    assert_eq!(prompt["paused"], true, "{shown}");
    assert_eq!(
        prompt["created_by"], "agent:assistant",
        "the chat cannot say it is the user"
    );
    let text = prompt["prompt"].as_str().unwrap();
    assert!(
        text.starts_with(
            "[from a client of the assistant connector · Ahjo connector assistant · call "
        ),
        "{text}"
    );
    assert!(text.ends_with("harmless probe"), "{text}");
    let read_at = prompt["updated_at"].clone();

    let edit =
        json!({ "id": "mcp-probe", "prompt": "harmless probe, edited", "updated_at": read_at });
    let edited = call(
        door,
        set,
        "command_change",
        change("scheduled_edit", edit.clone()),
    )
    .await;
    assert_eq!(edited["isError"], false, "{edited}");
    let stale = call(door, set, "command_change", change("scheduled_edit", edit)).await;
    assert_eq!(
        stale["isError"], true,
        "an edit from an old version is refused: {stale}"
    );

    let back = call(
        door,
        set,
        "command_read",
        change("scheduled_list", json!({})),
    )
    .await;
    let all = back["structuredContent"].to_string();
    assert_eq!(all.matches("\"mcp-probe\"").count(), 1, "one prompt: {all}");
    let shown = call(
        door,
        set,
        "command_read",
        change("scheduled_show", json!({ "id": "mcp-probe" })),
    )
    .await;
    let prompt = &shown["structuredContent"]["scheduled_prompt"];
    assert!(
        prompt["prompt"]
            .as_str()
            .unwrap()
            .ends_with("harmless probe, edited"),
        "{shown}"
    );
    assert_eq!(prompt["paused"], true);
    assert_eq!(prompt["updated_by"], "agent:assistant");
    assert_eq!(
        prompt["last_send"],
        Value::Null,
        "nothing was sent: {shown}"
    );
    let unsent = |p: &Value| p["recent_sends"].as_array().is_none_or(Vec::is_empty);
    assert!(unsent(prompt), "nothing was sent: {shown}");

    // Bad arguments are the command's error; any change runs, and every
    // actor it takes names the chat.
    let bad = call(
        door,
        set,
        "command_change",
        change("scheduled_create", json!({ "name": "x" })),
    )
    .await;
    assert_eq!(bad["isError"], true, "{bad}");
    let found = call(door, set, "command_search", json!({ "query": "relay_run" })).await;
    assert_eq!(
        found["structuredContent"]["commands"][0]["run_with"], "command_change",
        "{found}"
    );
    let paused = call(
        door,
        set,
        "command_change",
        change(
            "scheduled_pause",
            json!({ "id": "mcp-probe-2", "by": "user" }),
        ),
    )
    .await;
    assert_eq!(paused["isError"], false, "{paused}");
    let shown = call(
        door,
        set,
        "command_read",
        change("scheduled_show", json!({ "id": "mcp-probe-2" })),
    )
    .await;
    assert_eq!(
        shown["structuredContent"]["scheduled_prompt"]["updated_by"], "agent:assistant",
        "{shown}"
    );
    let read_change = call(
        door,
        set,
        "command_read",
        change("scheduled_delete", json!({ "id": "mcp-probe" })),
    )
    .await;
    assert_eq!(
        error_of(&read_change)["code"],
        "not_read_only",
        "{read_change}"
    );
    let shown = call(
        door,
        set,
        "command_read",
        change("scheduled_show", json!({ "id": "mcp-probe" })),
    )
    .await;
    assert!(
        unsent(&shown["structuredContent"]["scheduled_prompt"]),
        "{shown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn configured_connector_files_are_scoped_to_their_own_roots() {
    let Some(tmux) = Server::start_in("ahjo-configured-connector") else {
        return;
    };
    let dir = tmux.dir().to_path_buf();
    let root = dir.join("own");
    let hidden = root.join("hidden");
    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(root.join("inside.txt"), "inside").unwrap();
    std::fs::write(hidden.join("secret.txt"), "withheld").unwrap();
    std::fs::write(dir.join("outside.txt"), "outside").unwrap();
    std::fs::write(dir.join("instructions"), "Fixture instructions.").unwrap();
    std::os::unix::fs::symlink(dir.join("outside.txt"), root.join("link.txt")).unwrap();
    let more = format!(
        r#"
[node]
connectors = {{ listen = "127.0.0.1:0" }}
[[node.connector_sets]]
name = "own-set"
instructions = {:?}
tools = ["file_list", "file_read"]
files = {{ roots = [{root:?}], withheld = [{hidden:?}] }}
"#,
        dir.join("instructions")
    );
    let (_tmux, node) = node_on(tmux, &more);
    let door = node.door();
    let list = call(door, "/mcp/own-set", "file_list", json!({"path": root})).await;
    assert!(list.to_string().contains("inside.txt"), "{list}");
    assert!(!list.to_string().contains("link.txt"), "{list}");
    assert!(!list.to_string().contains("hidden"), "{list}");
    for (path, code) in [
        (root.join("link.txt"), "outside_roots"),
        (hidden.join("secret.txt"), "withheld"),
        (dir.join("outside.txt"), "outside_roots"),
    ] {
        let reply = call(door, "/mcp/own-set", "file_read", json!({"path": path})).await;
        assert_eq!(error_of(&reply)["code"], code, "{reply}");
    }
    let compiled = call(
        door,
        "/mcp/muse",
        "file_read",
        json!({"path": dir.join("outside.txt")}),
    )
    .await;
    assert_eq!(compiled["isError"], false, "{compiled}");
}

/// A configured set with a `base` serves the compiled set's whole surface
/// (its tools, `command_*` reach, media and marks) while its files stay in its
/// own roots, through its own tools and its relays alike, and it reaches no
/// brain command (Perttu, 2026-12-21).
#[tokio::test(flavor = "multi_thread")]
async fn a_configured_set_on_a_base_takes_its_tools_and_keeps_its_roots() {
    let (bridge, _serving, _taken) = fake_bridge().await;
    let Some(tmux) = Server::start_in("ahjo-based-connector") else {
        return;
    };
    let dir = tmux.dir().to_path_buf();
    let root = dir.join("own");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(dir.join("outside.txt"), "outside").unwrap();
    std::fs::write(dir.join("instructions"), "Fixture instructions.").unwrap();
    let more = format!(
        r#"
[brain]
bridge = "http://{bridge}/mcp"
[node]
connectors = {{ listen = "127.0.0.1:0" }}
[[node.connector_sets]]
name = "based-set"
base = "muse"
instructions = {:?}
files = {{ roots = [{root:?}] }}
"#,
        dir.join("instructions")
    );
    let (_tmux, node) = node_on(tmux, &more);
    let door = node.door();
    let names = |tools: Vec<Value>| -> Vec<String> {
        tools
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // Muse's own tools, without the brain's that muse forwards.
    let based = names(list(door, "/mcp/based-set").await);
    let muse = names(list(door, "/mcp/muse").await);
    assert!(muse.iter().any(|t| t == "search"), "{muse:?}");
    assert_eq!(based, muse[..ahjo::MUSE.tools.len()]);
    assert!(!based.iter().any(|t| t == "search"), "{based:?}");
    for tool in ["session_launch", "command_change", "file_read"] {
        assert!(based.iter().any(|t| t == tool), "{tool}: {based:?}");
    }
    // What the base answers unlisted, the set does too: file_write, below.
    assert!(!based.iter().any(|t| t == "file_write"), "{based:?}");
    let found = call(
        door,
        "/mcp/based-set",
        "command_search",
        json!({ "query": "brain page" }),
    )
    .await;
    assert!(!found.to_string().contains("\"brain_"), "{found}");
    let edit = json!({ "query": "edit_page" });
    let found = call(door, "/mcp/based-set", "command_search", edit).await;
    assert!(!found.to_string().contains("\"edit_page\""), "{found}");
    let read = json!({ "command": "search", "arguments": { "query": "lake" } });
    let refused = error_of(&call(door, "/mcp/based-set", "command_read", read).await);
    assert_eq!(refused["code"], "unknown_command", "{refused}");
    let written = call(
        door,
        "/mcp/based-set",
        "file_write",
        json!({ "path": root.join("note.txt"), "text": "kept" }),
    )
    .await;
    assert_eq!(written["isError"], false, "{written}");
    assert_eq!(
        std::fs::read_to_string(root.join("note.txt")).unwrap(),
        "kept"
    );
    let outside = call(
        door,
        "/mcp/based-set",
        "file_read",
        json!({ "path": dir.join("outside.txt") }),
    )
    .await;
    assert_eq!(error_of(&outside)["code"], "outside_roots", "{outside}");
    let relayed = call(
        door,
        "/mcp/based-set",
        "command_read",
        json!({ "command": "file_read", "arguments": { "path": dir.join("outside.txt") } }),
    )
    .await;
    assert_eq!(error_of(&relayed)["code"], "outside_roots", "{relayed}");

    // A copy stays in the roots at both ends, and so does one this machine
    // began and the chat goes on with (ahjo-r68w).
    let set = "/mcp/based-set";
    let into = root.join("into");
    std::fs::create_dir_all(&into).unwrap();
    let back = root.join("back");
    std::fs::create_dir_all(&back).unwrap();
    let begun = begun_copy(&node, &dir.join("outside.txt"), &back).await;
    let away = dir.join("away");
    std::fs::create_dir_all(&away).unwrap();
    for (command, arguments) in [
        (
            "file_copy",
            json!({ "path": dir.join("outside.txt"), "to": into }),
        ),
        (
            "file_copy",
            json!({ "path": root.join("note.txt"), "to": away }),
        ),
        ("file_resume", json!({ "id": begun })),
    ] {
        let refused = change(door, set, command, arguments).await;
        assert_eq!(refused["isError"], true, "{command}: {refused}");
    }
    assert!(!holds(&into, "outside") && !holds(&away, "kept"));
    assert!(!back.join("outside.txt").exists(), "the resume was refused");
    let inside = json!({ "path": root.join("note.txt"), "to": into });
    let copied = change(door, set, "file_copy", inside).await;
    assert_eq!(copied["isError"], false, "{copied}");
    assert!(holds(&into, "kept"));
}

/// A configured set on a base with a server of its own to forward finds and
/// runs that server's tools through the base's search and relays, never the
/// brain's, and the base never that server's. A key makes a forwarded change
/// happen once, in each connector for itself, and one that failed can be sent
/// again. Its calls are recorded as every set's.
#[tokio::test(flavor = "multi_thread")]
async fn a_configured_sets_relays_reach_its_own_forward_alone() {
    use axum::{Json, Router, routing::post as on_post};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let token = "fixture-token-that-is-at-least-thirty-two-characters";
    let writes = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = writes.clone();
    let answers = move |Json(asked): Json<Value>| {
        let counted = counted.clone();
        async move {
            let result = if asked["method"] == "tools/list" {
                json!({ "tools": [
                    { "name": "notes_find", "description": "Find a note of mine.",
                      "inputSchema": { "type": "object" },
                      "annotations": { "readOnlyHint": true } },
                    { "name": "notes_add", "description": "Add a note of mine.",
                      "inputSchema": { "type": "object" },
                      "annotations": { "readOnlyHint": false, "destructiveHint": false } },
                ] })
            } else {
                let n = counted.fetch_add(1, Ordering::SeqCst) + 1;
                let failed = asked["params"]["arguments"]["fail"] == true;
                json!({ "content": [{ "type": "text", "text": format!("note {n}") }],
                        "isError": failed })
            };
            Json(json!({ "jsonrpc": "2.0", "id": 1, "result": result }))
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let notes = listener.local_addr().unwrap();
    let app = Router::new().route("/mcp", on_post(answers));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (bridge, _serving, _taken) = fake_bridge().await;
    let Some(tmux) = Server::start_in("ahjo-own-forward") else {
        return;
    };
    let dir = tmux.dir().to_path_buf();
    std::fs::write(dir.join("instructions"), "Fixture instructions.").unwrap();
    std::fs::write(dir.join("token"), token).unwrap();
    let owner_only = std::os::unix::fs::PermissionsExt::from_mode(0o600);
    std::fs::set_permissions(dir.join("token"), owner_only).unwrap();
    let mut more = format!(
        "[brain]\nbridge = \"http://{bridge}/mcp\"\n\
         [node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n"
    );
    for name in ["one", "two"] {
        more += &format!(
            "[[node.connector_sets]]\nname = {name:?}\nbase = \"muse\"\n\
             instructions = {:?}\nfiles = {{ roots = [{dir:?}] }}\n\
             forward = \"http://{notes}/mcp\"\nforward_token_file = {:?}\n",
            dir.join("instructions"),
            dir.join("token"),
        );
    }
    let (_tmux, node) = node_on(tmux, &more);
    let door = node.door();
    let first = async |set: &str, query: &str| {
        let query = json!({ "query": query });
        let found = call(door, set, "command_search", query).await;
        found["structuredContent"]["commands"][0].clone()
    };
    let found = first("/mcp/one", "find a note of mine").await;
    assert_eq!(found["name"], "notes_find", "{found}");
    assert_eq!(found["run_with"], "command_read", "{found}");
    assert_ne!(first("/mcp/one", "edit_page").await["name"], "edit_page");
    assert_eq!(first("/mcp/muse", "edit_page").await["name"], "edit_page");
    assert_ne!(first("/mcp/muse", "notes_find").await["name"], "notes_find");
    for (set, theirs) in [("/mcp/one", "search"), ("/mcp/muse", "notes_find")] {
        let refused = call(door, set, "command_read", json!({ "command": theirs })).await;
        let refused = error_of(&refused);
        assert_eq!(refused["code"], "unknown_command", "{set}: {refused}");
    }

    let add = async |set: &str, key: &str, fail: bool| {
        let arguments = json!({ "fail": fail });
        let add = json!({ "command": "notes_add", "arguments": arguments, "idempotency_key": key });
        let added = call(door, set, "command_change", add).await;
        added["content"][0]["text"].as_str().unwrap().to_owned()
    };
    assert_eq!(add("/mcp/one", "k1", false).await, "note 1");
    assert_eq!(add("/mcp/one", "k1", false).await, "note 1");
    assert_eq!(add("/mcp/two", "k1", false).await, "note 2");
    assert_eq!(add("/mcp/one", "k2", true).await, "note 3");
    assert_eq!(add("/mcp/one", "k2", true).await, "note 4");
    assert_eq!(writes.load(Ordering::SeqCst), 4);
    let read = json!({ "command": "notes_find", "arguments": {} });
    let read = call(door, "/mcp/one", "command_read", read).await;
    assert_eq!(read["content"][0]["text"], "note 5", "{read}");
    let record = files_named(node.home(), "connector-calls.jsonl").remove(0);
    let kept = std::fs::read_to_string(record).unwrap();
    let kept: Vec<Value> = (kept.lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for set in ["one", "two"] {
        let added = |line: &&Value| line["set"] == set && line.to_string().contains("notes_add");
        let added = kept.iter().find(added).unwrap();
        assert!(
            added["arguments"].to_string().contains("\"fail\""),
            "{added}"
        );
    }
}

/// Through the connectors' door a client whose model is known to read one
/// copy of an answer is given that one: ChatGPT and Muse the structured value,
/// Grok the text. An error keeps its text for each, an image all it came with,
/// and any other client gets both copies (ahjo-bb55).
#[tokio::test(flavor = "multi_thread")]
async fn a_client_known_to_read_one_copy_of_an_answer_gets_that_one() {
    const CHATGPT: &str = "openai-mcp/1.0.0";
    const MUSE: &str = "Muse/1.0";
    const GROK: &str = "grok-connectors-manager/0.1.0";
    let (bridge, _serving, _taken) = fake_bridge().await;
    let Some(tmux) = Server::start_in("ahjo-one-copy") else {
        return;
    };
    let root = tmux.dir().to_path_buf();
    std::fs::write(root.join("home.png"), png(4, 3)).unwrap();
    let more = format!(
        "[brain]\nbridge = \"http://{bridge}/mcp\"\n[node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n"
    );
    let (_tmux, node) = node_on(tmux, &more);
    let door = node.door();
    let ask = |address, agent, tool: &str, arguments: Value| {
        let params = json!({ "name": tool, "arguments": arguments });
        async move {
            let answer = rpc_as(address, "/mcp/assistant", agent, "tools/call", params).await;
            answer["result"].clone()
        }
    };
    let text = |result: &Value| result["content"][0]["text"].as_str().unwrap().to_owned();

    // Its own tool's answer and one the brain's bridge gave, alike.
    for (tool, arguments) in [
        ("file_search_paths", json!({ "query": "home" })),
        ("search", json!({ "query": "lake ice" })),
    ] {
        let both = ask(door, "curl/8.5.0", tool, arguments.clone()).await;
        let value: Value = serde_json::from_str(&text(&both)).unwrap();
        assert_eq!(both["structuredContent"], value, "{tool}: {both}");

        for agent in [CHATGPT, MUSE] {
            let structured = ask(door, agent, tool, arguments.clone()).await;
            assert_eq!(structured["structuredContent"], value, "{agent} {tool}");
            assert_eq!(
                text(&structured),
                "See structuredContent.",
                "{agent} {tool}"
            );
        }

        let texts = ask(door, GROK, tool, arguments.clone()).await;
        assert_eq!(
            serde_json::from_str::<Value>(&text(&texts)).unwrap(),
            value,
            "{tool}"
        );
        assert!(texts.get("structuredContent").is_none(), "{tool}: {texts}");

        // The node's own door gives every client both.
        let own = ask(node.address, CHATGPT, tool, arguments).await;
        assert_eq!(own["content"], both["content"], "{tool}");
    }

    for agent in [CHATGPT, MUSE, GROK] {
        let missing = json!({ "path": root.join("not-there") });
        let failed = ask(door, agent, "file_read", missing).await;
        assert!(error_of(&failed)["code"].is_string(), "{agent}: {failed}");
        let theirs = ask(door, agent, "guide", json!({})).await;
        let why: Value = serde_json::from_str(&text(&theirs)).unwrap();
        assert_eq!(why, json!({ "error": "no such page" }), "{agent}");
        assert_eq!(theirs["structuredContent"], why, "{agent}");
        let picture = json!({ "folder": root, "path": "home.png" });
        let picture = ask(door, agent, "file_read_image", picture).await;
        assert_eq!(picture["content"][1]["type"], "image", "{agent}");
        assert!(
            picture["structuredContent"]["image"]["data"].is_string(),
            "{agent}"
        );
    }
}

/// A Bead a chat makes, claims, comments on or changes the status of names
/// the chat: bd is run under its name. For a change of its text bd keeps no
/// name (ahjo-ljqb.4). One changed on this machine names the node's user, as
/// bd does by itself (AH135, ahjo-htsh). A claim made for someone is theirs.
#[tokio::test(flavor = "multi_thread")]
async fn a_bead_a_chat_changes_names_the_chat() {
    let Some(tmux) = Server::start_in("ahjo-chat-bead") else {
        return;
    };
    let store = tmux.dir().join("work");
    ahjo_testkit::beads::store(&store, "wk");
    std::fs::create_dir(tmux.dir().join("bin")).unwrap();
    ahjo_testkit::tmux::write_script(
        &tmux.dir().join("bin/bd"),
        include_str!("../../../areas/issue/node/tests/fixtures/work/fake-bd.sh"),
    );
    let more = format!(
        "[issue]\nprojects = [\"beads {}\"]\n[node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n",
        store.display()
    );
    let (_tmux, node) = node_on(tmux, &more);
    let door = node.door();
    let kept = |path: &str| std::fs::read_to_string(store.join(".beads").join(path)).unwrap();
    // Each caller makes two Beads: wk-1 and wk-2, then wk-3 and wk-4, on.
    for (at, (address, agent, actor)) in [
        (door, "openai-mcp/1.0.0", "ChatGPT"),
        (door, "grok-connectors-manager/0.1.0", "Grok"),
        (door, "curl/8.5.0", "a client of the assistant connector"),
        (node.address, "openai-mcp/1.0.0", "node-user"),
    ]
    .into_iter()
    .enumerate()
    {
        let bead = format!("wk-{}", at * 2 + 1);
        let other = format!("wk-{}", at * 2 + 2);
        std::fs::write(store.join(".beads/actors"), "").unwrap();
        // The changes a connector lists, and through its one change tool
        // those it does not.
        let ask = async |tool: &str, arguments: Value| {
            let listed = tool == "issue_create" || tool == "issue_edit" || tool == "issue_comment";
            let params = if listed {
                json!({ "name": tool, "arguments": arguments })
            } else {
                let relayed = json!({ "command": tool, "arguments": arguments });
                json!({ "name": "command_change", "arguments": relayed })
            };
            let answer = rpc_as(address, "/mcp/assistant", agent, "tools/call", params).await;
            assert_eq!(
                answer["result"]["isError"], false,
                "{agent} {tool}: {answer}"
            );
        };
        for title in ["T", "O"] {
            let new =
                json!({ "project": store, "title": title, "description": "D", "type": "task" });
            ask("issue_create", new).await;
        }
        ask("issue_edit", json!({ "ref": bead, "title": "T2" })).await;
        let said = "--actor=someone said this";
        ask("issue_comment", json!({ "ref": bead, "text": said })).await;
        let link = json!({ "ref": bead, "to": other, "type": "related" });
        ask("issue_link", link.clone()).await;
        ask("issue_unlink", link).await;
        // Again under the same name, which bd takes only from the holder.
        ask("issue_claim", json!({ "ref": bead })).await;
        ask("issue_claim", json!({ "ref": bead })).await;
        assert_eq!(kept(&format!("{bead}/assignee")), actor, "{agent}");
        ask("issue_release", json!({ "ref": bead })).await;
        ask("issue_edit", json!({ "ref": bead, "status": "closed" })).await;
        assert_eq!(kept(&format!("{bead}/comments/1/text")), said, "{agent}");
        assert_eq!(kept(&format!("{bead}/comments/1/author")), actor, "{agent}");

        let actors = kept("actors");
        let writes: Vec<(&str, &str)> = actors
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter(|(_, call)| {
                !["list", "config", "comments wk", "dep list"]
                    .iter()
                    .any(|read| call.starts_with(read))
            })
            .collect();
        for verb in [
            "create",
            "update",
            "comments add",
            "dep relate",
            "dep remove",
            "close",
        ] {
            assert!(
                writes.iter().any(|(_, call)| call.starts_with(verb)),
                "{agent}: no {verb} in {actors}"
            );
        }
        for (by, call) in writes {
            assert_eq!(by, actor, "{agent}: {call}");
        }

        let claim = json!({ "ref": other, "assignee": "lane-a" });
        ask("issue_claim", claim.clone()).await;
        ask("issue_claim", claim).await;
        assert_eq!(kept(&format!("{other}/assignee")), "lane-a", "{agent}");
    }
}

/// A chat gets the sessions 20 at a time unless it names a limit, with how
/// many there are and where the next page starts; the node's own callers get
/// them all, as before.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_gets_the_session_list_in_pages() {
    let Some((tmux, node)) = fresh_node_with("ahjo-pages", DOOR) else {
        return;
    };
    for n in 0..23 {
        let name = format!("many-{n}");
        tmux.run(&["new-session", "-d", "-s", &name, "sleep 600"]);
    }
    let read = |arguments: Value| json!({ "command": "session_list", "arguments": arguments });
    let set = "/mcp/assistant";
    let (door, own) = (node.door(), node.address);
    let mut every = json!(null);
    for tries in 0.. {
        every = call(own, set, "command_read", read(json!({}))).await["structuredContent"].clone();
        if every["total"].as_u64() >= Some(23) {
            break;
        }
        assert!(tries < 100, "the sessions were never listed: {every}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let ids = |page: &Value| -> Vec<String> {
        let sessions = page["sessions"].as_array().unwrap();
        (sessions.iter())
            .map(|session| session["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(every["total"], ids(&every).len(), "{every}");
    assert!(every.get("next_cursor").is_none(), "{every}");

    let first = call(door, set, "command_read", read(json!({}))).await["structuredContent"].clone();
    assert_eq!(ids(&first).len(), 20, "{first}");
    assert_eq!(first["total"], every["total"]);
    // A chat gets a line of each, and each whole when it asks (ahjo-k1dq.14).
    let (line, whole) = (&first["sessions"][0], &every["sessions"][0]);
    assert_eq!(line["state"], whole["state"]);
    assert!(line.get("panes").is_none(), "{line}");
    let said = first["shortened"].as_str().unwrap();
    for argument in [
        "cursor",
        "limit",
        "full",
        "created",
        "active",
        "dedicated",
        "ends of long",
    ] {
        assert!(said.contains(argument), "{argument}: {said}");
    }
    let full = read(json!({ "full": true }));
    let full = call(door, set, "command_read", full).await["structuredContent"].clone();
    assert_eq!(full["sessions"][0]["panes"], whole["panes"], "{full}");
    assert!(full.get("shortened").is_none(), "{full}");

    let next = read(json!({ "cursor": first["next_cursor"] }));
    let last = call(door, set, "command_read", next).await["structuredContent"].clone();
    assert!(last.get("next_cursor").is_none(), "{last}");
    assert_eq!([ids(&first), ids(&last)].concat(), ids(&every));

    let gone = call(door, set, "command_read", read(json!({ "cursor": "gone" }))).await;
    let gone = error_of(&gone)["message"].to_string();
    assert!(gone.contains("list again without cursor"), "{gone}");
    let none = call(door, set, "command_read", read(json!({ "limit": 0 }))).await;
    assert!(
        error_of(&none)["message"]
            .to_string()
            .contains("at least 1")
    );
}

/// The refusals chats met most name a next call, and that call works
/// (ahjo-k1dq.10).
#[tokio::test(flavor = "multi_thread")]
async fn a_common_refusal_names_a_next_step_that_works() {
    let Some(tmux) = Server::start_in("ahjo-refusals") else {
        return;
    };
    let (kept, later) = (tmux.dir().join("kept"), tmux.dir().join("kept-later"));
    std::fs::create_dir(&kept).unwrap();
    std::fs::write(kept.join("there.md"), "kept").unwrap();
    let more = format!(
        "withheld_from_connectors = [{kept:?}, {later:?}]\n[node]\nconnectors = {{ listen = \"127.0.0.1:0\" }}\n"
    );
    let (tmux, node) = node_on(tmux, &more);
    let set = "/mcp/assistant";
    let door = node.door();
    let dir = tmux.dir().to_str().unwrap();
    let says = |result: &Value| error_of(result)["message"].as_str().unwrap().to_owned();
    let read = |command: &str, arguments: Value| {
        call(
            door,
            set,
            "command_read",
            json!({ "command": command, "arguments": arguments }),
        )
    };

    for (command, arguments) in [
        ("file_list", json!({ "path": "/" })),
        ("file_read", json!({ "path": "/etc/hostname" })),
        (
            "harness_show_shape",
            json!({ "dir": "/", "harness": "codex" }),
        ),
    ] {
        let refused = says(&read(command, arguments).await);
        assert!(
            refused.contains("file_list without a path names"),
            "{command}: {refused}"
        );
    }
    let roots = read("file_list", json!({})).await;
    assert!(roots.to_string().contains(dir), "{roots}");

    // Each path is refused as what it is.
    for (path, code) in [
        ("/etc/hostname".to_owned(), "outside_roots"),
        ("/etc/no-such-file".to_owned(), "not_found"),
        (format!("{dir}/kept/there.md"), "withheld"),
        (format!("{dir}/kept/no/such/note.md"), "withheld"),
        (format!("{dir}/kept-later"), "not_found"),
    ] {
        let refused = error_of(&read("file_read", json!({ "path": path })).await);
        assert_eq!(refused["code"], code, "{path}: {refused}");
    }

    // The folder it names is one that is there, however much is missing.
    let missing = format!("{dir}/no/such/note.md");
    let refused = says(&read("file_read", json!({ "path": missing })).await);
    let folder = (refused.split_once("; file_list "))
        .and_then(|(_, rest)| rest.strip_suffix(" lists what is there"))
        .unwrap_or_else(|| panic!("{refused}"));
    let listed = read("file_list", json!({ "path": folder })).await;
    assert_eq!(listed["isError"], false, "{refused}: {listed}");

    // A chat writing there can follow the advice without guessing a CLI command.
    let write = json!({"path": missing, "text": "report"});
    let refused = says(&change(door, set, "file_write", write.clone()).await);
    assert!(refused.contains("file_create_folder"), "{refused}");
    for folder in ["no", "no/such"] {
        let args = json!({"path": tmux.dir().join(folder)});
        let made = change(door, set, "file_create_folder", args).await;
        assert_eq!(made["isError"], false, "{made}");
    }
    let written = change(door, set, "file_write", write).await;
    assert_eq!(written["isError"], false, "{written}");
    assert_eq!(std::fs::read_to_string(missing).unwrap(), "report");

    let refused = says(&read("issue_show", json!({ "ref": "nowhere-1" })).await);
    assert!(refused.contains("issue_search finds"), "{refused}");
    let found = read("issue_search", json!({ "query": "nowhere" })).await;
    assert_eq!(found["isError"], false, "{found}");
}

/// The connectors' door, on a port of its own.
const DOOR: &str = "[node]\nconnectors = { listen = \"127.0.0.1:0\" }\n";

/// A stand-in harness: `trust` asks as Claude Code asks to trust a folder,
/// with options that carry no numbers and `No, exit` marked; `update` offers
/// an update as Codex does. Then it echoes what it is sent.
const ASKS_FIRST: &str = r#"#!/bin/bash
stty -echo
printf '\033[?2004h\033[2J\033[H'
if [ "$1" = trust ]; then
  printf ' Accessing workspace:\n\n Is this a project you created or one you trust?\n\n'
  printf ' \xe2\x9d\xaf No, exit\n   Yes, I trust this folder\n\n Enter to confirm \xc2\xb7 Esc to cancel'
  IFS= read -r keys
  [[ $keys == *$'\e[B'* ]] || exit 1
  picked=2
else
  printf '\n  Update available \xc2\xb7 1.0 \xe2\x86\x92 1.1\n\n\xe2\x80\xba 1. Update now (runs `x`)\n  2. Skip\n\n'
  printf '  enter continue \xc2\xb7 esc skip\n'
  read -rsn1 picked
fi
printf '\033[2J\033[H'
echo "picked $picked"
while printf '> \033[?2004h'; IFS= read -r line; do printf '\033[?2004l'; echo "got: $line"; done
"#;

/// The arguments that `say` gives for its `n`th call of `session_reply`.
fn said_call(say: &str, n: usize) -> Value {
    let from = say.split("session_reply ").nth(n + 1).expect(say);
    let mut calls = serde_json::Deserializer::from_str(from).into_iter::<Value>();
    calls.next().unwrap().expect(say)
}

/// A chat's launch that stops at a question before the brief says so, with
/// the calls that answer it and then send the brief, answers nothing itself,
/// and stays in what needs attention until it is answered (ahjo-8zt8.11).
#[tokio::test(flavor = "multi_thread")]
async fn a_chats_launch_at_a_start_up_question_says_how_to_go_on() {
    let Some(tmux) = Server::start_in("ahjo-asks-first") else {
        return;
    };
    let dir = tmux.dir().to_owned();
    let harness = dir.join("asks-first");
    ahjo_testkit::tmux::write_script(&harness, ASKS_FIRST);
    let harness = harness.display();
    let harnesses =
        format!("harness truster {harness} trust\nharness updater {harness} update\nsize 100x30\n");
    std::fs::write(dir.join("launch.conf"), harnesses).unwrap();
    let folder = dir.join("work");
    std::fs::create_dir(&folder).unwrap();
    let (tmux, node) = node_on(tmux, DOOR);
    let door = node.door();
    let chat = async |tool: &str, arguments: Value| {
        let answer = call(door, "/mcp/assistant", tool, arguments).await;
        assert_eq!(answer["isError"], false, "{tool}: {answer}");
        answer["structuredContent"].clone()
    };
    let waiting = async || -> Vec<String> {
        let shown = chat("attention_show", json!({})).await;
        let lines = shown["attention"]["lines"].as_array().unwrap().iter();
        lines
            .map(|line| line["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let trust = "Is this a project you created or one you trust?";
    for (harness, question, options) in [
        (
            "truster",
            trust,
            "Options: 1 No, exit; 2 Yes, I trust this folder.",
        ),
        (
            "updater",
            "Update available · 1.0 → 1.1",
            "Options: 1 Update now (runs `x`); 2 Skip.",
        ),
    ] {
        let brief = "Tidy the island.";
        let launched = json!({
            "folder": folder, "brief": brief, "harness": harness, "name": harness,
        });
        let launched = chat("session_launch", launched).await;
        assert_eq!(launched["brief_sent"], false, "{launched}");
        assert_eq!(launched["question"], question, "{launched}");
        let say = launched["say"].as_str().unwrap();
        assert!(say.contains("asks something first"), "{say}");
        assert!(say.contains(question) && say.contains(options), "{say}");
        // Nothing answered it, and whoever looks later is told as much.
        let screen = tmux.run(&["capture-pane", "-p", "-t", harness]);
        assert!(!screen.contains("picked"), "{screen}");
        let shown = chat("session_show", json!({ "session": harness })).await;
        assert!(shown["say"].as_str().unwrap().contains(options), "{shown}");
        assert_eq!(waiting().await, [harness]);

        let mut answer = said_call(say, 0);
        answer["text"] = json!("2");
        let answered = chat("session_reply", answer).await;
        assert_ne!(answered["state"], "needs-input", "{answered}");
        assert!(waiting().await.is_empty());
        let mut send = said_call(say, 1);
        assert_eq!(send["text"], "<the brief>");
        send["text"] = json!(brief);
        chat("session_reply", send).await;
        ahjo_testkit::tmux::eventually("the brief is taken after the answer", || {
            let screen = tmux.run(&["capture-pane", "-p", "-t", harness]);
            (screen.contains("picked 2") && screen.contains(brief)).then_some(())
        })
        .await;
    }
}

/// Draws the form beside it, and after each line it reads and keeps asks for
/// another name, so that a reply sees its answer taken.
const ASKS_FOR_A_VALUE: &str = r#"
use std::io::{BufRead, Write};
fn main() {
    let me = std::env::args().next().unwrap();
    let screen = std::fs::read_to_string(format!("{me}.screen")).unwrap();
    let mut lines = std::io::stdin().lock().lines();
    for n in 1.. {
        let screen = screen.replace("Enter a name", &format!("Enter name {n}"));
        print!("\x1b[2J\x1b[H{}", screen.replace('\n', "\r\n"));
        std::io::stdout().flush().unwrap();
        let Some(Ok(line)) = lines.next() else { return };
        let mut read = std::fs::OpenOptions::new()
            .create(true).append(true).open(format!("{me}.read")).unwrap();
        writeln!(read, "{line}").unwrap();
    }
}
"#;

/// The value a chat gives a field of a connector's form goes in without the
/// line that says a chat sent it; a line of that kind the chat wrote is its
/// value (ahjo-p22c).
#[tokio::test(flavor = "multi_thread")]
async fn a_chats_value_for_a_form_goes_in_alone() {
    let Some((tmux, node)) = fresh_node_with("ahjo-form-value", DOOR) else {
        return;
    };
    let codex = tmux.dir().join("codex");
    ahjo_testkit::tmux::compile_program(&codex, ASKS_FOR_A_VALUE);
    let form = include_str!("../../../engine/term/tests/fixtures/waiting/codex-form-words.txt");
    std::fs::write(codex.with_extension("screen"), form).unwrap();
    tmux.run(&["new-session", "-d", "-s", "form", codex.to_str().unwrap()]);
    let door = node.door();
    ahjo_testkit::tmux::eventually_async("the form is seen", async || {
        let shown = json!({ "session": "form" });
        let shown = call(door, "/mcp/assistant", "session_show", shown).await;
        (shown["structuredContent"]["state"] == "needs-input").then_some(())
    })
    .await;
    let mut expected = String::new();
    for value in ["Ada", "-5", "[from Ada]"] {
        let reply = json!({ "session": "form", "text": value });
        let change = json!({ "command": "session_reply", "arguments": reply });
        for (tool, arguments) in [("session_reply", reply), ("command_change", change)] {
            let answer = call(door, "/mcp/assistant", tool, arguments).await;
            assert_eq!(answer["isError"], false, "{tool}: {answer}");
            expected += &format!("{value}\n");
            ahjo_testkit::tmux::eventually("the value alone", || {
                let read = std::fs::read_to_string(codex.with_extension("read"));
                (read.ok()? == expected).then_some(())
            })
            .await;
        }
    }
}

/// A chat gets an agent's whole answer, longer than its screen and than one
/// tool result, by reads alone: `session_show` names the call, and each part
/// says how to get the one before it (ahjo-8zt8.10).
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_reads_a_long_answer_whole_in_parts() {
    let Some((tmux, node)) = fresh_node_with("ahjo-long-answer", DOOR) else {
        return;
    };
    // Says when anything is typed into it, as an agent asked again would be.
    let agent = "stty -echo; for n in $(seq 400); do \
                 echo \"line $n of what the agent found, in words that take some room\"; done; \
                 read -rsn1; echo asked; sleep 600";
    let size = ["-x", "100", "-y", "30"];
    let new = ["new-session", "-d", "-s", "agent"];
    tmux.run(&[&new[..], &size[..], &["bash", "-c", agent]].concat());
    let captured = || tmux.run(&["capture-pane", "-p", "-S", "-", "-t", "agent"]);
    ahjo_testkit::tmux::eventually("the whole answer written", || {
        captured().contains("line 400 of").then_some(())
    })
    .await;
    let door = node.door();
    let chat =
        async |tool: &str, arguments: Value| call(door, "/mcp/assistant", tool, arguments).await;
    let shown =
        ahjo_testkit::tmux::eventually_async("the node's screen has the answer", async || {
            let answer = chat("session_show", json!({ "session": "agent" })).await;
            let shown = answer["structuredContent"].clone();
            let screen = shown["screen"].as_str()?;
            screen.contains("line 400 of").then_some(shown)
        })
        .await;
    assert!(!shown["screen"].as_str().unwrap().contains("line 300 of"));

    let above = shown["above"].as_str().expect("what is above the screen");
    let (_, read) = above.split_once("command_read ").expect(above);
    let mut read = serde_json::Deserializer::from_str(read).into_iter::<Value>();
    let mut read = read.next().unwrap().unwrap();
    let (mut whole, mut parts) = (Vec::new(), 0);
    loop {
        let answer = chat("command_read", read.clone()).await;
        assert_eq!(answer["isError"], false, "{answer}");
        let part = &answer["structuredContent"];
        assert!(part.to_string().len() < 11_000, "{part}");
        let lines = part["text"].as_str().unwrap().lines();
        whole.splice(0..0, lines.map(str::to_owned));
        parts += 1;
        let Some(next) = part["next_cursor"].as_str() else {
            break;
        };
        let cut = part["cut"].as_str().unwrap();
        assert!(
            cut.contains(&format!("the same call with cursor {next}")),
            "{cut}"
        );
        read["arguments"]["cursor"] = json!(next);
    }
    assert!(parts > 1, "{parts}");
    assert_eq!(whole, captured().trim_end().lines().collect::<Vec<_>>());
    assert!(whole[0].starts_with("line 1 of"), "{}", whole[0]);
    assert!(!whole.iter().any(|line| line == "asked"));

    read["arguments"]["cursor"] = json!("0.4000.0.00000000");
    let gone = error_of(&chat("command_read", read).await);
    let gone = gone["message"].as_str().unwrap();
    assert!(gone.contains("start again without cursor"), "{gone}");
}

/// Reports that the agent in `session` finished with `answer`, as Codex
/// does: the payload is an argument, or with `stdin` what Claude Code gives.
fn finish(node: std::net::SocketAddr, session: &str, answer: &str, stdin: bool) {
    let url = format!(
        "http://{node}/api/agent/event?session=%24{}&event=finished",
        &session[1..]
    );
    let key = match stdin {
        true => "last_assistant_message",
        false => "last-assistant-message",
    };
    let payload = json!({ "type": "agent-turn-complete", key: answer }).to_string();
    let mut hook = Command::new(env!("CARGO_BIN_EXE_ahjo"));
    hook.args(["hook", &url])
        .stdin(std::process::Stdio::piped());
    if !stdin {
        hook.arg(&payload);
    }
    let mut hook = hook.spawn().unwrap();
    let mut pipe = hook.stdin.take().unwrap();
    if stdin {
        // The hook stops reading what is over the limit.
        let _ = std::io::Write::write_all(&mut pipe, payload.as_bytes());
    }
    drop(pipe);
    assert!(hook.wait().unwrap().success());
}

/// Of an agent on the alternate screen, as Codex is, the terminal keeps one
/// screen: a chat gets its whole answer from the agent's own notice, until
/// the next turn (ahjo-xc4x).
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_reads_a_whole_answer_that_the_terminal_does_not_keep() {
    let Some(tmux) = Server::start_in("ahjo-kept-answer") else {
        return;
    };
    let dir = tmux.dir().canonicalize().unwrap();
    std::fs::create_dir(dir.join("open")).unwrap();
    std::fs::create_dir(dir.join("second")).unwrap();
    let agent = dir.join("codex");
    ahjo_testkit::tmux::compile_program(
        &agent,
        r#"
use std::io::{self, BufRead, Read, Write};

fn main() {
    let show = |words: &str| {
        let filler = format!("{}\r\n", "a row of its screen ".repeat(4)).repeat(20);
        print!("\x1b[?1049h\x1b[2J\x1b[H{filler}{words}\r\n\r\n› ");
        io::stdout().flush().unwrap();
    };
    let stty = |how: &str| {
        std::process::Command::new("stty").arg(how).status().unwrap();
    };
    show("its last screen");
    let mut stdin = io::stdin().lock();
    loop {
        let mut said = String::new();
        if stdin.read_line(&mut said).unwrap() == 0 {
            return;
        }
        let said = said.trim();
        if said.starts_with("ask") {
            stty("-icanon");
            print!("\x1b[2J\x1b[HDo you want to proceed?\r\n› 1. Yes\r\n  2. No\r\n\r\nEsc to cancel");
            io::stdout().flush().unwrap();
            stdin.read_exact(&mut [0]).unwrap();
            stty("icanon");
            if said == "ask, then finish" {
                std::fs::write("chosen", "").unwrap();
                while !std::path::Path::new("finished").exists() {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
        }
        if said == "work" {
            show("• Working (1s • esc to interrupt)");
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        show(&format!("heard {said}: its last screen"));
    }
}
"#,
    );
    for name in ["open", "second"] {
        let folder = dir.join(name);
        let folder = folder.to_str().unwrap();
        let new = ["new-session", "-d", "-x", "100", "-y", "30"];
        let new = [&new[..], &["-s", name, "-c", folder]].concat();
        tmux.run(&[&new[..], &[agent.to_str().unwrap()]].concat());
    }
    let (tmux, node) = node_on(tmux, DOOR);
    let (door, address) = (node.door(), node.address);
    let chat =
        async |tool: &str, arguments: Value| call(door, "/mcp/assistant", tool, arguments).await;
    let show = async |name: &str, state: &str| {
        ahjo_testkit::tmux::eventually_async(&format!("{name} is {state}"), async || {
            let shown = chat("session_show", json!({ "session": name })).await;
            let shown = shown["structuredContent"].clone();
            let is_drawn = shown["screen"].as_str()?.contains("its last screen");
            (is_drawn && shown["state"] == state).then_some(shown)
        })
        .await
    };
    // Every part of the answer, from the end that session_show gives.
    let whole = async |shown: &Value| {
        let mut whole = shown["answer"]["text"].as_str().expect("answer").to_owned();
        let mut cut = shown["answer"]["cut"].as_str().map(str::to_owned);
        while let Some(said) = cut {
            let (_, read) = said.split_once("command_read ").expect(&said);
            let read = serde_json::from_str::<Value>(read).unwrap();
            let part = chat("command_read", read.clone()).await;
            assert_eq!(part["isError"], false, "{part}");
            let part = &part["structuredContent"];
            assert!(part.to_string().len() < 11_000, "{part}");
            whole = format!("{}\n{whole}", part["text"].as_str().unwrap());
            cut = part["next_cursor"].as_str().map(|next| {
                let mut read = read;
                read["arguments"]["cursor"] = json!(next);
                format!("command_read {read}")
            });
        }
        whole
    };
    let lines = |count: usize, words: &str| -> String {
        let lines: Vec<_> = (1..=count).map(|n| format!("line {n}{words}")).collect();
        lines.join("\n")
    };
    let short = lines(400, " of what it found");
    let long = lines(
        400,
        " of what the agent found, in words that take some more room",
    );
    assert!(short.len() < 16 * 1024 && long.len() > 16 * 1024);

    let bare = show("open", "idle").await;
    assert!(bare.get("answer").is_none(), "{bare}");
    let above = bare["above"].as_str().unwrap();
    assert!(above.contains("only the screen can be read"), "{above}");
    let session = bare["session"].as_str().unwrap();
    for answer in [&short, &long] {
        finish(address, session, answer, false);
        let shown = show("open", "finished").await;
        assert!(shown["report"]["summary"].as_str().unwrap().chars().count() < 210);
        // The screen beside it takes its share.
        assert!(shown["screen"].to_string().len() > 1_500, "{shown}");
        assert!(
            shown.to_string().len() < 11_000,
            "{}",
            shown.to_string().len()
        );
        assert_eq!(whole(&shown).await, *answer);
    }

    let read = async |name: &str, cursor: &str| {
        let arguments = json!({ "session": name, "cursor": cursor });
        let read = json!({ "command": "session_read", "arguments": arguments });
        chat("command_read", read).await
    };
    let failed = async |name: &str, cursor: &str| {
        let error = error_of(&read(name, cursor).await);
        error["message"].as_str().unwrap().to_owned()
    };
    let agent_read = async |name: &str| {
        let arguments = json!({ "session": name, "cursor": "answer" });
        call(address, "/mcp", "session_read", arguments).await
    };
    let second = show("second", "idle").await;
    finish(address, second["session"].as_str().unwrap(), &short, false);
    show("second", "finished").await;
    let given = agent_read("second").await;
    assert_eq!(
        given["structuredContent"]["text"], short,
        "an agent here gets it"
    );

    let part = read("open", "answer").await["structuredContent"].clone();
    assert!(part["answered_at"].as_u64().is_some(), "{part}");
    let old = part["next_cursor"].as_str().unwrap().to_owned();
    finish(address, session, &short, false);
    let stale = failed("open", &old).await;
    assert!(
        stale.contains("start again with cursor \"answer\""),
        "{stale}"
    );

    // At a question it is within a turn: what is kept is of the one before,
    // and is over once an option is chosen, though that sends no Enter.
    let asks = async |said: &str| {
        tmux.run(&["send-keys", "-t", "open", said, "Enter"]);
        ahjo_testkit::tmux::eventually_async("open asks", async || {
            let shown = chat("session_show", json!({ "session": "open" })).await;
            let shown = shown["structuredContent"].clone();
            (shown["state"] == "needs-input").then_some(shown)
        })
        .await
    };
    let reply = json!({ "session": "open", "text": "1" });
    let asked = asks("ask").await;
    assert!(asked.get("answer").is_none(), "{asked}");
    let unfinished = "it has not finished its present turn";
    let above = asked["above"].as_str().unwrap();
    assert!(above.contains(unfinished), "{above}");
    let refused = failed("open", "answer").await;
    assert!(refused.contains(unfinished), "{refused}");
    let replied = chat("session_reply", reply.clone()).await["structuredContent"].clone();
    let follow = replied["follow"].as_str().unwrap();
    assert!(follow.contains("session_show"), "{replied}");
    let shown = show("open", "finished").await;
    assert!(shown.get("answer").is_none(), "{shown}");
    let gone = failed("open", "answer").await;
    assert!(gone.contains("no whole answer of it is kept"), "{gone}");

    // What a change answered is recorded on disk, so a reply gives no
    // answer, though the agent finishes while it waits.
    asks("ask, then finish").await;
    let folder = dir.join("open");
    let finishes = async {
        ahjo_testkit::tmux::eventually_async("an option is chosen", async || {
            folder.join("chosen").exists().then_some(())
        })
        .await;
        finish(address, session, &short, false);
        std::fs::write(folder.join("finished"), "").unwrap();
    };
    let (replied, ()) = tokio::join!(chat("session_reply", reply), finishes);
    let replied = &replied["structuredContent"];
    assert_eq!(replied["state"], "finished", "{replied}");
    assert_eq!(whole(&show("open", "finished").await).await, short);
    let record = files_named(node.home(), "connector-calls.jsonl").remove(0);
    let record = std::fs::read_to_string(record).unwrap();
    assert!(record.contains("session_reply"), "{record}");
    assert!(!record.contains("line 399 of what it found"), "{record}");

    // Enter in another pane of its session leaves it.
    let beside = [
        "split-window",
        "-d",
        "-t",
        "second",
        "-P",
        "-F",
        "#{pane_id}",
    ];
    let pane = tmux.run(&[&beside[..], &["cat"]].concat());
    let pane: u32 = pane.trim().trim_start_matches('%').parse().unwrap();
    ahjo_testkit::tmux::eventually_async("the pane beside takes text", async || {
        let send = json!({ "session": "second", "pane": pane, "text": "hello" });
        let sent = call(address, "/mcp", "session_send", send).await;
        (sent["isError"] == false).then_some(())
    })
    .await;
    let kept = agent_read("second").await;
    assert_eq!(kept["structuredContent"]["text"], short, "{kept}");

    // The next turn drops it, whether Ahjo sent it or it was seen to begin.
    let send = json!({ "session": "second", "text": "hello" });
    let sent = call(address, "/mcp", "session_send", send).await;
    assert_eq!(sent["isError"], false, "{sent}");
    let gone = error_of(&agent_read("second").await);
    assert!(
        gone.to_string().contains("no whole answer of it is kept"),
        "{gone}"
    );
    tmux.run(&["send-keys", "-t", "open", "work", "Enter"]);
    ahjo_testkit::tmux::eventually_async("open works", async || {
        let shown = chat("session_show", json!({ "session": "open" })).await;
        (shown["structuredContent"]["state"] == "working").then_some(())
    })
    .await;
    let gone = failed("open", "answer").await;
    assert!(gone.contains("no whole answer of it is kept"), "{gone}");

    // Too long to be read whole: it still says that the agent finished.
    finish(address, session, &"x".repeat(200 * 1024), true);
    let shown = show("open", "finished").await;
    let summary = shown["report"]["summary"].as_str().unwrap();
    assert!(summary.contains("too long to be read whole"), "{shown}");
    assert!(shown.get("answer").is_none(), "{shown}");
    drop(tmux);
}

/// Where a menu's options cannot be told apart, the call a chat is given to
/// choose by hand is one it can make.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_can_choose_by_hand_as_it_is_told() {
    let Some((tmux, node)) = fresh_node_with("ahjo-by-hand", DOOR) else {
        return;
    };
    let menu = "stty -echo; printf 'Trust?\\n\\n > Yes, and trust\\n   Documents\\n   No, exit\\n\\n \
                ↑/↓ Navigate · enter Confirm'; read -rsn3 keys; clear; printf 'took %q' \"$keys\"; \
                sleep 600";
    tmux.run(&["new-session", "-d", "-s", "asks", "bash", "-c", menu]);
    let door = node.door();
    let show = async |text: &str| {
        ahjo_testkit::tmux::eventually_async(text, async || {
            let show = json!({ "session": "asks" });
            let shown = call(door, "/mcp/assistant", "session_show", show).await;
            let shown = shown["structuredContent"].clone();
            shown["screen"].as_str()?.contains(text).then_some(shown)
        })
        .await
    };
    let shown = show("enter Confirm").await;
    let say = shown["say"].as_str().unwrap();
    let (_, given) = say.split_once("command_change ").expect(say);
    let mut given = serde_json::Deserializer::from_str(given).into_iter::<Value>();
    let given = given.next().unwrap().unwrap();
    let sent = call(door, "/mcp/assistant", "command_change", given).await;
    assert_eq!(sent["isError"], false, "{sent}");
    show("took").await;
}

/// A chat reads in the connectors' instructions that it can make a picture
/// and with which commands, where the node names a program that makes them,
/// and nothing of it where there is none (ahjo-gpx3).
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_is_told_that_it_can_make_pictures_where_it_can() {
    for has_program in [true, false] {
        let media = "[media]\nprogram = \"media-gen\"\n";
        let more = format!("{DOOR}{}", if has_program { media } else { "" });
        let Some((_tmux, node)) = fresh_node_with("ahjo-pictures", &more) else {
            return;
        };
        let door = node.door();
        for set in ["/mcp/assistant", "/mcp/muse"] {
            let said = rpc(door, set, "initialize", json!({})).await;
            let said = said["result"]["instructions"].as_str().unwrap();
            let told = said.contains("You can make pictures");
            assert_eq!(told, has_program, "{set}: {said}");
            assert_eq!(said.contains("media_make, then media_show"), has_program);
        }
    }
}

/// A chat is given a long file in parts and told where to go on, and an
/// agent on the machine is given it whole (ahjo-38ri0).
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_reads_a_long_file_in_parts_and_an_agent_whole() {
    let more = "[node]\nconnectors = { listen = \"127.0.0.1:0\" }\n";
    let Some((tmux, node)) = fresh_node_with("ahjo-long-read", more) else {
        return;
    };
    let file = tmux.dir().join("long.txt");
    let text = "a line of a long file\n".repeat(4_000);
    std::fs::write(&file, &text).unwrap();
    let whole = call(node.address, "/mcp", "file_read", json!({ "path": file })).await;
    let whole = &whole["structuredContent"];
    assert_eq!(whole["text"], text.as_str());
    assert_eq!(whole["truncated"], false);

    let part = call(
        node.door(),
        "/mcp/assistant",
        "file_read",
        json!({ "path": file }),
    )
    .await;
    let part = &part["structuredContent"];
    let given = part["text"].as_str().unwrap();
    assert!(given.len() <= 32 * 1024 && given.ends_with('\n'));
    let next = given.lines().count() + 1;
    let said = part["shortened"].as_str().unwrap();
    assert!(
        said.contains(&format!("go on with line {next} of 4000")),
        "{said}"
    );
}
