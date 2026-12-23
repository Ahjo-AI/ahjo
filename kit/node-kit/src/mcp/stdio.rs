//! `ahjo mcp`: MCP over stdio for agents that start their servers as
//! processes. It relays each line to the local node's `/mcp`, or with areas
//! named to `/mcp/<area>,...`, and prints the answer, so the node serves and
//! logs every call it finishes either way. Calls of tools the server lists
//! as read-only run beside everything else, so a long one holds up nothing,
//! and one its client cancels is hung up on, which ends it at the server. One
//! called with a `key` goes on there when its caller leaves, so the server is
//! told of its cancel too.
//! All other messages go one after another as sent, and a change once begun
//! runs to its end: cancelling it halfway could leave it half made. A read
//! sent before a change is answered may not see that change.
//! Run by an agent in one of the node's sessions, each tool call names that
//! session ([`crate::from`]).
//! [`relay`] does it for any server, a product's on another machine too.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use futures_util::future::{AbortHandle, abortable};
use futures_util::stream::FuturesUnordered;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::http::PATH;
use super::rpc::{CANCELLED, CANCELS};
use crate::product;

/// How long a server may take to accept a message's connection: a machine
/// that is switched off never answers.
const CONNECT: Duration = Duration::from_secs(5);

/// The server that messages are relayed to.
pub(crate) struct Relay<'a> {
    /// What an error calls it.
    pub who: String,
    /// Its `host:port`, asked for each message: it may have started again
    /// at another. None when it is not running.
    pub at: &'a (dyn Fn() -> Option<String> + Sync),
    pub path: String,
    /// The only server to answer, by its label ([`product::SERVER`]).
    pub meant: Option<String>,
    /// This program, as the call log names it.
    pub agent: String,
    /// How long an answer may take; None where a command may wait for hours.
    pub within: Option<Duration>,
}

/// Relays stdin to the node at `node` (`addr:port`) until stdin ends: to
/// the servers of `areas`, or every one when none is named.
pub async fn stdio(node: &str, areas: &[String]) -> Result<()> {
    let path = match areas {
        [] => PATH.to_owned(),
        areas => format!("{PATH}/{}", areas.join(",")),
    };
    relay(&Relay {
        who: format!("ahjo node at {node}"),
        at: &|| Some(node.to_owned()),
        path,
        meant: None,
        agent: "ahjo-mcp-stdio".to_owned(),
        within: None,
    })
    .await
}

/// Relays stdin to the server until stdin ends and what it asked is
/// answered.
pub(crate) async fn relay(server: &Relay<'_>) -> Result<()> {
    relay_between(server, tokio::io::stdin(), tokio::io::stdout()).await
}

async fn relay_between(
    server: &Relay<'_>,
    stdin: impl AsyncRead + Unpin,
    mut stdout: impl AsyncWrite + Unpin,
) -> Result<()> {
    let mut lines = BufReader::new(stdin).lines();
    let mut reading = true;
    // The tools a tools/list answer said only read.
    let mut readers: HashSet<String> = HashSet::new();
    // Every message at the server: any number of reads, and one other.
    let mut answers = FuturesUnordered::new();
    let mut reads: HashMap<String, (AbortHandle, Option<String>)> = HashMap::new();
    let mut in_turn = false;
    // What waits for that other one, as sent.
    let mut waiting: VecDeque<(Value, String)> = VecDeque::new();
    let begin = |read: Option<String>, line: String| {
        let (answer, handle) = abortable(answer(server, line));
        (handle, async move { (read, answer.await) })
    };
    loop {
        if !in_turn && let Some((_, line)) = waiting.pop_front() {
            answers.push(begin(None, line).1);
            in_turn = true;
        }
        if !reading && answers.is_empty() {
            return Ok(());
        }
        tokio::select! {
            line = lines.next_line(), if reading => {
                let Some(line) = line? else {
                    reading = false;
                    continue;
                };
                if line.trim().is_empty() {
                    continue;
                }
                let message: Value = serde_json::from_str(&line).unwrap_or_default();
                let id = message["id"].clone();
                if message["method"] == CANCELLED {
                    let id = &message["params"]["requestId"];
                    if let Some((read, keyed)) = reads.remove(&id.to_string()) {
                        read.abort();
                        if let Some(cancel) = keyed {
                            answers.push(begin(Some(String::new()), cancel).1);
                        }
                    } else if !id.is_null() {
                        waiting.retain(|(of, _)| of != id);
                    }
                } else if !id.is_null()
                    && message["method"] == "tools/call"
                    && (message["params"]["name"].as_str()).is_some_and(|t| readers.contains(t))
                {
                    let (handle, read) = begin(Some(id.to_string()), line);
                    reads.insert(id.to_string(), (handle, cancel_of(&message)));
                    answers.push(read);
                } else {
                    waiting.push_back((id, line));
                }
            }
            Some((read, answer)) = answers.next(), if !answers.is_empty() => {
                // A cancelled read gets no answer.
                let Ok(answer) = answer else { continue };
                match read {
                    Some(id) => drop(reads.remove(&id)),
                    None => {
                        in_turn = false;
                        learn(&mut readers, answer.as_deref());
                    }
                }
                if let Some(answer) = answer {
                    stdout.write_all(answer.trim_end().as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    stdout.flush().await?;
                }
            }
        }
    }
}

/// What tells the server that `call` is cancelled, when it has a key.
fn cancel_of(call: &Value) -> Option<String> {
    let asked = &call["params"];
    asked["arguments"]["key"].as_str()?;
    let cancels = json!({"name": asked["name"], "arguments": asked["arguments"]});
    let params = json!({"requestId": call["id"], "_meta": {CANCELS: cancels}});
    Some(json!({"jsonrpc": "2.0", "method": CANCELLED, "params": params}).to_string())
}

/// Notes which tools only read, when `answer` is one to `tools/list`.
fn learn(readers: &mut HashSet<String>, answer: Option<&str>) {
    let answer: Value = (answer.and_then(|a| serde_json::from_str(a).ok())).unwrap_or_default();
    for tool in answer["result"]["tools"].as_array().into_iter().flatten() {
        let Some(name) = tool["name"].as_str() else {
            continue;
        };
        if tool["annotations"]["readOnlyHint"] == true {
            readers.insert(name.to_owned());
        } else {
            readers.remove(name);
        }
    }
}

/// What to print for one line of stdin, if anything.
async fn answer(server: &Relay<'_>, line: String) -> Option<String> {
    let line = from_here(line).await;
    match post(server, &line).await {
        Ok(answer) => answer,
        Err(error) => failed(&line, &format!("{}: {error:#}", server.who)),
    }
}

/// The server's answer to one message: `None` for a notification's 202. A
/// modern request's error comes with a 400 or 404 and is still the answer.
async fn post(server: &Relay<'_>, message: &str) -> Result<Option<String>> {
    let Relay { path, agent, .. } = server;
    let at = (server.at)().context("not running")?;
    let mut stream = tokio::time::timeout(CONNECT, TcpStream::connect(&at))
        .await
        .with_context(|| format!("{at} did not answer within {} s", CONNECT.as_secs()))?
        .context("connecting")?;
    let meant = (server.meant.as_ref()).map_or_else(String::new, |label| {
        format!("{}: {label}\r\n", product::SERVER)
    });
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {at}\r\nUser-Agent: {agent}\r\n\
         Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
         {meant}{}Content-Length: {}\r\nConnection: close\r\n\r\n{message}",
        headers(message),
        message.len()
    );
    let mut response = Vec::new();
    let answered = async {
        stream.write_all(request.as_bytes()).await?;
        stream.read_to_end(&mut response).await
    };
    match server.within {
        None => answered.await?,
        Some(within) => {
            let late = || {
                let within = within.as_secs();
                format!("{at} did not answer within {within} s; it may still do what was asked")
            };
            (tokio::time::timeout(within, answered).await).with_context(late)??
        }
    };
    let response = String::from_utf8(response).context("the answer is not UTF-8")?;
    let (head, body) = response.split_once("\r\n\r\n").context("no answer")?;
    let status = head.split(' ').nth(1).unwrap_or("");
    match status {
        "200" => Ok(Some(body.to_owned())),
        "202" => Ok(None),
        "400" | "404" if jsonrpc(body) => Ok(Some(body.to_owned())),
        _ => bail!("answered {status}: {}", refusal(body)),
    }
}

/// What a refusal that is no JSON-RPC answer says.
fn refusal(body: &str) -> String {
    (serde_json::from_str::<Value>(body).ok())
        .and_then(|said| Some(said["error"]["message"].as_str()?.to_owned()))
        .unwrap_or_else(|| body.trim().to_owned())
}

/// A `tools/call` that names the agent session this relay runs in, if it
/// runs in one ([`crate::from`]); any other message as it is.
async fn from_here(line: String) -> String {
    let Ok(mut message) = serde_json::from_str::<Value>(&line) else {
        return line;
    };
    let meta = &message["params"]["_meta"];
    if message["method"] != "tools/call"
        || !message["params"].is_object()
        || !(meta.is_null() || meta.is_object())
    {
        return line;
    }
    let Some(sender) = crate::from::Session::here().await else {
        return line;
    };
    message["params"]["_meta"][crate::from::META] =
        serde_json::to_value(sender).expect("a session is JSON");
    message.to_string()
}

/// Whether `body` is a JSON-RPC answer.
fn jsonrpc(body: &str) -> bool {
    serde_json::from_str::<Value>(body).is_ok_and(|answer| answer.get("jsonrpc").is_some())
}

/// The headers HTTP carries for a modern message, which stdio has none of:
/// its revision, method and tool, each only when the message has it.
fn headers(message: &str) -> String {
    let Ok(message) = serde_json::from_str::<Value>(message) else {
        return String::new();
    };
    let mut headers = String::new();
    let plain = |value: &str| value.chars().all(|c| c.is_ascii_graphic() || c == ' ');
    let mut add = |name: &str, value: Option<&str>| {
        if let Some(value) = value.filter(|v| plain(v)) {
            headers.push_str(&format!("{name}: {value}\r\n"));
        }
    };
    let protocol = message["params"]["_meta"][super::rpc::PROTOCOL].as_str();
    if protocol.is_some() {
        add("MCP-Protocol-Version", protocol);
        add("Mcp-Method", message["method"].as_str());
        if message["method"] == "tools/call" {
            add("Mcp-Name", message["params"]["name"].as_str());
        }
    }
    headers
}

/// An error answer to `message` if it was a request, so its caller is not
/// left waiting.
fn failed(message: &str, error: &str) -> Option<String> {
    let id = serde_json::from_str::<Value>(message)
        .ok()?
        .get("id")?
        .clone();
    let answer =
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": error } });
    Some(answer.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It takes the connection and never says a word.
    #[tokio::test]
    async fn a_server_that_hangs_is_given_up_on() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap().to_string();
        let server = Relay {
            who: "lamps".into(),
            at: &|| Some(at.clone()),
            path: PATH.into(),
            meant: None,
            agent: "test".into(),
            within: Some(Duration::from_millis(50)),
        };
        let error = post(&server, "{}").await.unwrap_err();
        assert!(
            error.to_string().contains("did not answer within"),
            "{error}"
        );
    }

    /// The next message to reach the server, and the connection it waits on.
    async fn arrives(listener: &tokio::net::TcpListener) -> (Value, BufReader<TcpStream>) {
        let mut from = BufReader::new(listener.accept().await.unwrap().0);
        let mut length = 0;
        loop {
            let mut line = String::new();
            from.read_line(&mut line).await.unwrap();
            if let Some(told) = line.strip_prefix("Content-Length: ") {
                length = told.trim().parse().unwrap();
            }
            if line.trim().is_empty() {
                break;
            }
        }
        let mut body = vec![0; length];
        from.read_exact(&mut body).await.unwrap();
        (serde_json::from_slice(&body).unwrap(), from)
    }

    async fn answers(mut to: BufReader<TcpStream>, id: u64, result: Value) {
        let body = json!({"jsonrpc": "2.0", "id": id, "result": result});
        let answer = format!("HTTP/1.1 200 OK\r\n\r\n{body}");
        to.write_all(answer.as_bytes()).await.unwrap();
    }

    /// Cancelling cuts off a read, takes back a change that has not begun,
    /// and leaves one that has to finish and be answered (ahjo-pwjo).
    #[tokio::test]
    async fn a_cancelled_change_finishes_once_begun() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap().to_string();
        let here = || Some(at.clone());
        let server = Relay {
            who: "lamps".into(),
            at: &here,
            path: PATH.into(),
            meant: None,
            agent: "test".into(),
            within: None,
        };
        let (mut client, stdin) = tokio::io::duplex(4096);
        let (stdout, printed) = tokio::io::duplex(4096);
        let client = async move {
            let mut printed = BufReader::new(printed).lines();
            let call = |id: u64, tool: &str| {
                json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                    "params": {"name": tool, "arguments": {}}})
            };
            let cancel = |id: u64| {
                json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                    "params": {"requestId": id}})
            };
            let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
            client
                .write_all(format!("{list}\n").as_bytes())
                .await
                .unwrap();
            let tools = json!({"tools": [
                {"name": "look", "annotations": {"readOnlyHint": true}},
                {"name": "light", "annotations": {"readOnlyHint": false}},
            ]});
            answers(arrives(&listener).await.1, 1, tools).await;
            printed.next_line().await.unwrap().unwrap();

            for call in [call(2, "light"), call(3, "light"), call(4, "look")] {
                client
                    .write_all(format!("{call}\n").as_bytes())
                    .await
                    .unwrap();
            }
            let (one, two) = (arrives(&listener).await, arrives(&listener).await);
            let (change, mut read) = if one.0["id"] == 2 {
                (one, two)
            } else {
                (two, one)
            };
            assert_eq!((&change.0["id"], &read.0["id"]), (&json!(2), &json!(4)));

            for id in [2, 3, 4] {
                client
                    .write_all(format!("{}\n", cancel(id)).as_bytes())
                    .await
                    .unwrap();
            }
            // The read is hung up on, so the cancels before its own were read.
            assert_eq!(read.1.read(&mut [0]).await.unwrap(), 0);
            answers(change.1, 2, json!({})).await;
            drop(client);
            let mut left = Vec::new();
            while let Some(line) = printed.next_line().await.unwrap() {
                left.push(serde_json::from_str::<Value>(&line).unwrap()["id"].clone());
            }
            assert_eq!(
                left,
                [json!(2)],
                "the read and the change not begun are gone"
            );
        };
        let both = async { tokio::join!(relay_between(&server, stdin, stdout), client) };
        let (relayed, ()) = tokio::time::timeout(Duration::from_secs(30), both)
            .await
            .unwrap();
        relayed.unwrap();
    }
}
