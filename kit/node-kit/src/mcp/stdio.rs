//! `ahjo mcp`: MCP over stdio for agents that start their servers as
//! processes. It relays each line to the local node's `/mcp`, or with areas
//! named to `/mcp/<area>,...`, and prints the answer, so the node serves and
//! logs every call either way. Run by an agent in one of the node's
//! sessions, each tool call names that session ([`crate::from`]).
//! [`relay`] does it for any server, a product's on another machine too.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::http::PATH;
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

/// Relays stdin to the server until stdin ends.
pub(crate) async fn relay(server: &Relay<'_>) -> Result<()> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let line = from_here(line).await;
        let answer = match post(server, &line).await {
            Ok(answer) => answer,
            Err(error) => failed(&line, &format!("{}: {error:#}", server.who)),
        };
        if let Some(answer) = answer {
            stdout.write_all(answer.trim_end().as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
    }
    Ok(())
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
}
