//! Send, through Ahjo Swarm. The Brain app has no sessions of its own: a
//! page's reference goes to the node Swarm is set to (its `app.json`), as
//! `view_send`, and the node hands it to the Swarm app connected to it,
//! which opens Send to Session holding it, so the session is picked where
//! the sessions are.
//!
//! The other machines whose brains can be read are Swarm's too: the nodes
//! its fleet last saw, by device, each with the address its node answered at.

use crate::brain::{NODE, Remote};
use ahjo_app_kit::Error;
use ahjo_app_kit::link::http;
use ahjo_app_kit::settings::{self, DEFAULT_NODE, Settings};
use serde_json::{Value, json};
use std::time::Duration;

/// The node the view command waits on answers within five seconds.
const WAIT: Duration = Duration::from_secs(8);

/// The first node Ahjo Swarm on this device follows.
pub fn node() -> String {
    settings::swarm()
        .and_then(|s| s.dials().into_iter().next())
        .map(|dial| dial.address)
        .unwrap_or_else(|| DEFAULT_NODE.to_string())
}

/// The other machines Ahjo Swarm knows, one a device, by name: each read
/// through the first of its nodes with an address.
pub fn nodes() -> Vec<Remote> {
    let Some(settings) = settings::swarm() else {
        return vec![];
    };
    others(&settings, this_machine().as_deref())
}

fn others(s: &Settings, here: Option<&str>) -> Vec<Remote> {
    let mut out: Vec<Remote> = vec![];
    for known in s.nodes.values() {
        let device = known.device.trim();
        if device.is_empty()
            || known.address.is_empty()
            || here.is_some_and(|h| h.eq_ignore_ascii_case(device))
            || out.iter().any(|r| r.name.eq_ignore_ascii_case(device))
        {
            continue;
        }
        out.push(Remote {
            name: device.to_string(),
            url: known.address.clone(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// This machine's name, as its node names its device: the hostname, in
/// lower case (WSL takes Windows' name).
fn this_machine() -> Option<String> {
    let name = if cfg!(windows) {
        std::env::var("COMPUTERNAME").ok()
    } else {
        std::fs::read_to_string("/proc/sys/kernel/hostname").ok()
    }?;
    Some(name.trim().to_lowercase()).filter(|n| !n.is_empty())
}

/// What one sends of a page: its file, as the Brain tab sent it, which an
/// agent on the node opens.
pub fn reference(file: &str) -> String {
    format!("brain page {file}")
}

/// The call that hands `text` to Swarm's Send, saying that the user pressed
/// it: for an agent's Swarm opens no panel.
fn call(text: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "view_send", "arguments": { "text": text },
            "_meta": { ahjo_app_kit::view::BY_USER: true },
        },
    })
}

/// Hands `text` to Swarm's Send.
pub async fn send(node: &str, text: &str) -> Result<(), Error> {
    let call = call(text).to_string();
    let body = Some(("application/json", call.as_bytes()));
    let (status, answer) = http::send(node, "POST", "/mcp", &[], body, WAIT)
        .await
        .map_err(|e| NODE.no_answer(&e))?;
    if status != 200 {
        return Err(Error::new(
            "send_refused",
            format!("Ahjo Swarm's node refused it ({status})"),
        ));
    }
    read_answer(&answer)
}

/// A tool call's answer: done, or the node's words for why not.
fn read_answer(body: &[u8]) -> Result<(), Error> {
    let answer: Value = serde_json::from_slice(body).map_err(|_| {
        Error::new(
            "unreadable_answer",
            "the node answered in a way not understood",
        )
    })?;
    let result = &answer["result"];
    if result["isError"] == false {
        return Ok(());
    }
    if let Some(m) = answer["error"]["message"].as_str() {
        return Err(if m.starts_with("Unknown tool") {
            Error::new(
                "node_outdated",
                "Ahjo Swarm's node is older than this Send; update Ahjo.",
            )
        } else {
            Error::new("send_refused", m)
        });
    }
    let said: Value = result["content"][0]["text"]
        .as_str()
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or(Value::Null);
    Err(match said["code"].as_str() {
        Some("no_app") => Error::new(
            "no_app",
            "Ahjo Swarm is not open on its node; open it and Send again.",
        ),
        _ => Error::new(
            "send_refused",
            said["message"].as_str().unwrap_or("the node refused it"),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_says_that_the_user_pressed_it() {
        assert_eq!(
            call("a")["params"]["_meta"],
            json!({ "ahjo/by-user": true })
        );
    }

    #[test]
    fn the_nodes_answer_says_whether_swarm_took_it() {
        let ok = br#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{}"}],"isError":false}}"#;
        assert_eq!(read_answer(ok), Ok(()));
        let none = br#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"code\":\"no_app\",\"message\":\"No Ahjo Swarm app is connected to this node.\"}"}],"isError":true}}"#;
        assert!(
            read_answer(none)
                .unwrap_err()
                .message
                .starts_with("Ahjo Swarm is not open")
        );
        let other = br#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"code\":\"timeout\",\"message\":\"The app did not answer within 5 s.\"}"}],"isError":true}}"#;
        assert_eq!(
            read_answer(other).unwrap_err(),
            Error::new("send_refused", "The app did not answer within 5 s.")
        );
        let old = br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"Unknown tool: view_send"}}"#;
        assert_eq!(read_answer(old).unwrap_err().code, "node_outdated");
    }

    #[test]
    fn the_other_machines_are_swarms_nodes_but_this_one() {
        let s: Settings = serde_json::from_value(json!({"nodes": {
            "n1": {"device": "lantern", "environment": "wsl", "address": "http://100.64.0.1:7300"},
            "n2": {"device": "rig", "environment": "linux", "address": "http://100.64.0.2:7300"},
            "n3": {"device": "rig", "environment": "windows", "address": "http://100.64.0.3:7300"},
            "n4": {"device": "away", "environment": "linux"},
        }}))
        .unwrap();
        let names: Vec<(String, String)> = others(&s, Some("lantern"))
            .into_iter()
            .map(|r| (r.name, r.url))
            .collect();
        assert_eq!(
            names,
            [("rig".to_string(), "http://100.64.0.2:7300".to_string())]
        );
    }
}
