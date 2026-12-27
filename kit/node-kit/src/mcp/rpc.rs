//! JSON-RPC as MCP uses it, in both its eras. A request whose `_meta`
//! names its protocol revision (2026-07-28 on) stands alone: it needs no
//! `initialize`, its answer says `resultType` and the server, and a client
//! learns the server with `server/discover`. An older client's
//! `initialize`, `ping` and the tools are answered as they always were, on
//! the same endpoint. One message in, at most one answer out;
//! notifications and the caller's own answers get none.

use serde_json::{Value, json};

use super::{Mcp, Reach, Reads, call_log, sets, upstream};
use crate::Command;
use ahjo_core::Error;

/// The revisions an older client negotiates with `initialize`, newest
/// first. Typed tools include their structured results alongside text.
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// The revisions whose every request names itself in `_meta`.
pub(super) const MODERN: &[&str] = &["2026-07-28"];

pub(super) const PROTOCOL: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

/// How long a client may keep a tool list or what `server/discover` said:
/// the tools change when the node restarts, and a schema's choices (a
/// harness, a project) when its config does.
const LIST_TTL_MS: u64 = 60_000;

const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_VERSION: i64 = -32022;

/// Who is calling: their address and client, and the door and tool set
/// the call came by, for the call log.
pub(super) struct Caller {
    pub who: String,
    pub transport: &'static str,
    /// The tool set the call is to, if it is to one.
    pub set: Option<String>,
    /// Whether it came through the connectors' door (`[node] connectors`).
    pub connector: bool,
    /// It is a test's, run on this machine ([`super::test_proof`]).
    pub is_test: bool,
    /// Through the connectors' door, what the client said of where the call
    /// comes from: its MCP session and the message's `_meta`, kept in the
    /// record so a call can be traced back to its chat (ahjo-8zt8).
    pub context: Option<serde_json::Value>,
    /// The call it made through the connectors' door, until its answer is
    /// ready and it is recorded.
    pub kept: std::sync::Mutex<Option<super::notice::Kept>>,
}

/// What the HTTP request's headers said of the message, for a modern
/// request to agree with: `MCP-Protocol-Version`, `Mcp-Method` and
/// `Mcp-Name`. Each is checked only when it is there.
#[derive(Default)]
pub(super) struct Said {
    pub protocol: Option<String>,
    pub method: Option<String>,
    pub name: Option<String>,
}

/// A JSON-RPC error: its code, message and any data.
struct Failed {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl Failed {
    fn new(code: i64, message: impl Into<String>) -> Failed {
        Failed {
            code,
            message: message.into(),
            data: None,
        }
    }
}

impl From<(i64, String)> for Failed {
    fn from((code, message): (i64, String)) -> Failed {
        Failed::new(code, message)
    }
}

type Answer = Result<Value, Failed>;

/// An answer and the HTTP status it goes with: 200, or for a modern
/// request's error the status its revision names (400 for a bad request or
/// version, 404 for an unknown method).
pub(super) struct Answered {
    pub body: Value,
    pub status: u16,
}

/// What a client says to cancel a call.
pub(super) const CANCELLED: &str = "notifications/cancelled";

/// In a cancel's `_meta`: the `name` and `arguments` of the cancelled call.
/// The request's id alone names no call here, where any client may use it.
pub(super) const CANCELS: &str = "ahjo/cancels";

/// The answer to one message to the servers `reach` names, if it wants one.
pub(super) async fn answer(
    mcp: &Mcp,
    reach: &Reach,
    caller: &Caller,
    message: &Value,
    said: &Said,
) -> Option<Answered> {
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // An answer from the caller needs none; anything else is malformed.
        return (message.get("result").is_none() && message.get("error").is_none()).then(|| {
            Answered {
                body: reply(
                    &Value::Null,
                    Err(Failed::new(INVALID_REQUEST, "not a request")),
                ),
                status: 200,
            }
        });
    };
    let params = message.get("params").unwrap_or(&Value::Null);
    if method == CANCELLED && !caller.connector {
        let call = &params["_meta"][CANCELS];
        if let Some(name) = call["name"].as_str()
            && let Some(command) = mcp.command(reach, name)
            && let Some(cancel) = &command.cancelled
        {
            cancel(call["arguments"].clone());
        }
    }
    let id = message.get("id")?;
    let modern = params["_meta"].get(PROTOCOL).is_some() || method == "server/discover";
    if !modern {
        let answer = match method {
            "initialize" => Ok(initialize(mcp, params, &mcp.instructions(reach))),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(mcp.list(reach, &params["_meta"]).await),
            "tools/call" => called(mcp, reach, caller, params).await,
            _ => Err(Failed::new(METHOD_NOT_FOUND, format!("no method {method}"))),
        };
        return Some(Answered {
            body: reply(id, answer),
            status: 200,
        });
    }
    let answer = match admit(method, params, said) {
        Err(failed) => Err(failed),
        Ok(()) => match method {
            "server/discover" => Ok(discover(&mcp.instructions(reach))),
            "tools/list" => {
                let mut listed = mcp.list(reach, &params["_meta"]).await;
                listed["ttlMs"] = json!(LIST_TTL_MS);
                listed["cacheScope"] = json!("private");
                Ok(listed)
            }
            "tools/call" => called(mcp, reach, caller, params).await,
            // `ping` and `initialize` belong to the older revisions.
            _ => Err(Failed::new(METHOD_NOT_FOUND, format!("no method {method}"))),
        },
    };
    let status = match &answer {
        Ok(_) => 200,
        Err(failed) if failed.code == METHOD_NOT_FOUND => 404,
        Err(_) => 400,
    };
    let answer = answer.map(|mut result| {
        result["resultType"] = json!("complete");
        result["_meta"][SERVER_INFO] = server_info(mcp);
        result
    });
    Some(Answered {
        body: reply(id, answer),
        status,
    })
}

/// Why a modern request is refused before it runs: a revision this server
/// does not speak, a header that says otherwise than the message, or no
/// client capabilities.
fn admit(method: &str, params: &Value, said: &Said) -> Result<(), Failed> {
    let meta = &params["_meta"];
    let Some(version) = meta[PROTOCOL].as_str() else {
        return Err(Failed::new(
            INVALID_PARAMS,
            format!("_meta needs {PROTOCOL}, one of {}", MODERN.join(", ")),
        ));
    };
    let differs = |header: &str, value: Option<&str>, wanted: &str| {
        value.filter(|value| *value != wanted).map(|value| {
            Failed::new(
                HEADER_MISMATCH,
                format!("the {header} header says {value}, the message {wanted}"),
            )
        })
    };
    if let Some(failed) = differs("MCP-Protocol-Version", said.protocol.as_deref(), version)
        .or_else(|| differs("Mcp-Method", said.method.as_deref(), method))
        .or_else(|| {
            let name = params["name"].as_str().unwrap_or_default();
            (method == "tools/call")
                .then(|| differs("Mcp-Name", said.name.as_deref(), name))
                .flatten()
        })
    {
        return Err(failed);
    }
    if !MODERN.contains(&version) {
        return Err(Failed {
            code: UNSUPPORTED_VERSION,
            message: format!(
                "protocol {version} is not one this server speaks per request; it speaks {} \
                 (and {} through initialize)",
                MODERN.join(", "),
                VERSIONS.join(", ")
            ),
            data: Some(json!({ "supported": MODERN, "requested": version })),
        });
    }
    if !meta[CLIENT_CAPABILITIES].is_object() {
        return Err(Failed::new(
            INVALID_PARAMS,
            format!("_meta needs {CLIENT_CAPABILITIES}, an object ({{}} when there are none)"),
        ));
    }
    Ok(())
}

fn server_info(mcp: &Mcp) -> Value {
    json!({ "name": mcp.server.name(), "version": crate::VERSION })
}

/// What `server/discover` answers: the revisions, what this server does,
/// and its instructions, for as long as a tool list may be kept.
fn discover(instructions: &str) -> Value {
    json!({
        "supportedVersions": MODERN,
        "capabilities": { "tools": {} },
        "instructions": instructions,
        "ttlMs": LIST_TTL_MS,
        "cacheScope": "private",
    })
}

/// An error answer for a message that could not be read.
pub(super) fn unreadable(error: &serde_json::Error) -> Value {
    reply(
        &Value::Null,
        Err(Failed::new(
            -32700,
            format!("the message does not read as JSON: {error}"),
        )),
    )
}

fn reply(id: &Value, answer: Answer) -> Value {
    match answer {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(failed) => {
            let mut error = json!({ "code": failed.code, "message": failed.message });
            if let Some(data) = failed.data {
                error["data"] = data;
            }
            json!({ "jsonrpc": "2.0", "id": id, "error": error })
        }
    }
}

fn initialize(mcp: &Mcp, params: &Value, instructions: &str) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = asked
        .and_then(|asked| VERSIONS.iter().find(|v| **v == asked))
        .unwrap_or(&VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": server_info(mcp),
        "instructions": instructions,
    })
}

/// What a call answers, in the one copy the caller's client reads where
/// that is known.
async fn called(mcp: &Mcp, reach: &Reach, caller: &Caller, params: &Value) -> Answer {
    let mut result = call(mcp, reach, caller, params).await?;
    if let Some(reads) = mcp.reads(reach, caller) {
        one_copy(&mut result, reads);
    }
    Ok(result)
}

/// Said in place of an answer's text to a client that reads the
/// structured copy: MCP wants some content, and a client that shows only
/// text says where the rest went.
const ELSEWHERE: &str = "See structuredContent.";

/// Takes the copy of an answer its client does not read out of `result`,
/// when its text and its structured value say the same. Anything else (an
/// error, an image, text of its own) stays as it is.
fn one_copy(result: &mut Value, reads: Reads) {
    if result["isError"] == true {
        return;
    }
    let Some([only]) = result["content"].as_array().map(Vec::as_slice) else {
        return;
    };
    let same = only["text"]
        .as_str()
        .filter(|_| only["type"] == "text")
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .is_some_and(|text| result.get("structuredContent") == Some(&text));
    if !same {
        return;
    }
    match reads {
        Reads::Text => {
            result
                .as_object_mut()
                .expect("a result with content is an object")
                .shift_remove("structuredContent");
        }
        Reads::Structured => result["content"][0]["text"] = ELSEWHERE.into(),
    }
}

async fn call(mcp: &Mcp, reach: &Reach, caller: &Caller, params: &Value) -> Answer {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| Failed::new(INVALID_PARAMS, "name is required"))?;
    // MCP lets a request carry fields that a server does not know. One of
    // these in place of the arguments would run the tool without any.
    if params.get("arguments").is_none_or(Value::is_null)
        && let Some(sent) = ["args", "input"]
            .iter()
            .find(|at| params.get(**at).is_some())
    {
        return Err(Failed::new(
            INVALID_PARAMS,
            format!("{name} was not run: send its arguments as arguments, not {sent}"),
        ));
    }
    let Some(command) = mcp.command(reach, name) else {
        let forwarded = forward(mcp, reach, caller, name, params);
        let sender = mcp.sender(caller, params);
        if let Some(answer) = crate::from::scope(sender, forwarded).await {
            return answer;
        }
        let closed = mcp.closed(reach, name);
        // An unknown name could be anything, so the log doesn't echo it; the
        // connectors' private record keeps it, as a chat's fumble.
        call_log::record(
            mcp.server.name(),
            caller,
            "<unknown>",
            mcp.node.as_str(),
            "unknown",
        );
        if caller.connector {
            mcp.notice(
                caller,
                name,
                Some(params.get("arguments").cloned().unwrap_or(json!({}))),
                super::notice::Call::ended(
                    super::notice::call_id(),
                    super::notice::Started::now(),
                    false,
                    Err(closed
                        .as_ref()
                        .map_or_else(|| "unknown tool".to_owned(), Error::to_string)),
                ),
            );
        }
        if let Some(closed) = closed {
            return Ok(content(Err(closed), None));
        }
        let elsewhere = mcp.elsewhere(reach, name);
        return Err(Failed::new(
            INVALID_PARAMS,
            format!("Unknown tool: {name}{elsewhere}"),
        ));
    };
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let sender = mcp.sender(caller, params);
    let relayed = relay(mcp, reach, caller, name, command, &args);
    if let Some(answer) = crate::from::scope(sender.clone(), relayed).await {
        return answer;
    }
    let image = mcp
        .answering(reach, command, &args)
        .and_then(|answering| super::image_field(&answering.output_schema))
        .map(str::to_owned);
    let run = mcp.invoke(caller, sender, name, command, args);
    let run = crate::from::scope_by_user(mcp.by_user(caller, params), run);
    let outcome = super::CHAT
        .scope(mcp.passed_on_for(caller, params), run)
        .await;
    Ok(content(outcome, image.as_deref()))
}

/// A call of `name` that the set `reach` forwards, if it is one of a
/// forwarded server's tools, or was called so: the server's own result, or its own JSON-RPC
/// error. When no server says it has it, and one does not answer and has never
/// listed its tools, that is the tool's error.
async fn forward(
    mcp: &Mcp,
    reach: &Reach,
    caller: &Caller,
    name: &str,
    params: &Value,
) -> Option<Answer> {
    let servers = mcp.forward(reach);
    let started = super::notice::Started::now();
    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
    let sent = caller.connector.then(|| arguments.clone());
    // Only a name the server listed is logged; any other could be anything.
    let (logged, changes, outcome) = match sets::serving(servers, name).await {
        Ok(found) => {
            let (upstream, tools) = found?;
            let (name, tool) = tools.tool(name)?;
            let changes = !sets::effect(tool).reads();
            (
                name.to_owned(),
                changes,
                super::CHAT
                    .scope(mcp.chat(caller), upstream.call(name, arguments))
                    .await,
            )
        }
        Err(error) => ("<unknown>".to_owned(), true, Err(error)),
    };
    let call = Forwarded {
        called: name,
        logged: &logged,
        sent,
        started,
        changes,
    };
    Some(ended(mcp, caller, call, outcome))
}

/// A call of `command_read` or `command_change`, made as `called`, that names
/// a tool of a server the set `reach` forwards: run there, if its hints say
/// it does what the relay runs, and answered as a direct call of it is. A
/// key makes a change through `command_change` happen once, as it does for
/// Swarm's commands. None when it names no such tool: the relay answers.
async fn relay(
    mcp: &Mcp,
    reach: &Reach,
    caller: &Caller,
    called: &str,
    relay: &Command,
    args: &Value,
) -> Option<Answer> {
    if relay.name != sets::READ && relay.name != sets::CHANGE {
        return None;
    }
    let relays = mcp.relays(reach)?;
    let mut given = relays.given(relay.name, args)?;
    let started = super::notice::Started::now();
    let (upstream, tools) = match sets::serving(&relays.forward, &given.command).await {
        Ok(found) => found?,
        // The name may be one of its tools, so what stands in the way is said.
        Err(error) => {
            let call = Forwarded {
                called,
                logged: relay.name,
                sent: caller.connector.then(|| args.clone()),
                started,
                changes: relay.name == sets::CHANGE,
            };
            return Some(ended(mcp, caller, call, Err(error)));
        }
    };
    let (now, tool) = tools.tool(&given.command)?;
    given.command = now.to_owned();
    let effect = sets::effect(tool);
    let outcome = match relays.admits(relay.name, &given.command, effect) {
        Err(refused) => Err(refused),
        // A key is kept apart for each connector, as Mcp::invoke keeps it.
        Ok(()) => {
            let set = caller.connector.then(|| caller.set.clone()).flatten();
            let run = relays.forwarded(upstream, relay, given, args);
            super::CONNECTOR_SET
                .scope(set, super::CHAT.scope(mcp.chat(caller), run))
                .await
        }
    };
    let ok = matches!(&outcome, Ok(upstream::Answer::Result(r)) if r["isError"] != true);
    call_log::relayed(
        relay.name,
        tool["name"].as_str().unwrap_or_default(),
        mcp.node.as_str(),
        if ok { "ok" } else { "failed" },
    );
    let call = Forwarded {
        called,
        logged: relay.name,
        sent: caller.connector.then(|| args.clone()),
        started,
        changes: relay.name == sets::CHANGE,
    };
    Some(ended(mcp, caller, call, outcome))
}

/// A call that went to a forwarded server, for the log and the record.
struct Forwarded<'a> {
    /// The tool the caller named.
    called: &'a str,
    /// The name the log says.
    logged: &'a str,
    /// Its arguments, if it came through the connectors' door.
    sent: Option<Value>,
    started: super::notice::Started,
    changes: bool,
}

/// Logs and records `call` as it ended, and gives its answer: the server's
/// own result or JSON-RPC error, or `outcome`'s as the tool's error.
fn ended(
    mcp: &Mcp,
    caller: &Caller,
    call: Forwarded,
    outcome: Result<upstream::Answer, Error>,
) -> Answer {
    let answered = match &outcome {
        Ok(upstream::Answer::Result(result)) if result["isError"] != true => "ok",
        _ => "failed",
    };
    call_log::record(
        mcp.server.name(),
        caller,
        call.logged,
        mcp.node.as_str(),
        answered,
    );
    let ended = match &outcome {
        Ok(upstream::Answer::Result(result)) if result["isError"] == true => {
            Err("the tool answered an error".to_owned())
        }
        Ok(upstream::Answer::Result(result)) => Ok(Some(result)),
        Ok(upstream::Answer::Refused { code, message, .. }) => Err(format!("{message} ({code})")),
        Err(error) => Err(error.to_string()),
    };
    mcp.notice(
        caller,
        call.called,
        call.sent,
        super::notice::Call::ended(super::notice::call_id(), call.started, call.changes, ended),
    );
    match outcome {
        Ok(upstream::Answer::Result(result)) => Ok(result),
        Ok(upstream::Answer::Refused {
            code,
            message,
            data,
        }) => Err(Failed {
            code,
            message,
            data,
        }),
        Err(error) => Ok(content(Err(error), None)),
    }
}

/// A tool's outcome as JSON text, plus the matching structured value when
/// the call succeeded. The field `image` names ([`super::image_field`]) is
/// given as image content after the text, not in the text. The structured
/// value keeps it: ChatGPT's tool wrapper reads only that, and drops image
/// content.
fn content(mut outcome: Result<Value, Error>, image: Option<&str>) -> Value {
    let picture = match (&mut outcome, image) {
        (Ok(Value::Object(fields)), Some(field)) => fields.shift_remove(field),
        _ => None,
    };
    let (text, failed) = match &outcome {
        Ok(value) => (value.to_string(), false),
        Err(error) => (
            serde_json::to_string(error).expect("an error is JSON"),
            true,
        ),
    };
    let mut result = json!({ "content": [{ "type": "text", "text": text }], "isError": failed });
    if let Some(picture) = &picture {
        result["content"]
            .as_array_mut()
            .expect("content is a list")
            .push(json!({
                "type": "image",
                "data": picture["data"],
                "mimeType": picture["mime_type"],
            }));
    }
    if let Ok(mut value) = outcome {
        if let (Some(field), Some(picture)) = (image, picture) {
            value[field] = picture;
        }
        result["structuredContent"] = value;
    }
    result
}
