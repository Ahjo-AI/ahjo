//! What the connectors' door (`[node] connectors`) keeps and tells the
//! user. Every call through it is recorded with its arguments, reads too,
//! one JSON line in `connector-calls.jsonl` in the node's dir: what the chats
//! ask for is the material for tuning the connectors (ahjo-8zt8, AH77).
//!
//! The user is mailed for one thing: a client never seen through the door
//! before (its set, the product its User-Agent names, and the Cloudflare
//! Access user when the tunnel says it), on its first message of any kind.
//! So a stolen connector credential used from another client is told, even
//! if it only reads; clients that come together are told together
//! ([`super::new_clients`]). The clients seen are kept in
//! `connector-clients`. A test that proves it runs on this machine
//! ([`super::test_proof`]) is recorded as one, is not told, and makes no
//! client known, so a real one of the same name is still told. No call is mailed, whatever it did (Perttu,
//! 2026-12-17, SQ52: "Only these five"): one that could not be recorded is
//! said in the node's log.
//!
//! For a notice the configured command is run, with `{kind:
//! "connector_write", subject, body}` on stdin as `[relays] notify_command`
//! is. It runs beside the call and never holds it up; one that fails is said in
//! the node's log.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::HeaderMap;
use serde_json::{Value, json};

use super::new_clients::{New, NewClients};
use super::rpc::Caller;
use super::test_proof;

/// The longest text of one argument the record keeps: a brief or a page
/// whole, a large file's content cut.
const KEPT: usize = 64 << 10;

/// The longest a notice may take to go.
const NOTICE_LASTS: Duration = Duration::from_secs(120);

/// The shape of a line in the record, raised when a field changes meaning
/// or goes; a new field leaves it. Fields, version 1 (ahjo-8zt8.6): `v`;
/// `id`, unique with `node`; `build`, the node's version, which fixes the
/// tool sets and instructions the chat saw; `set` and `tool`; `started_at`,
/// `ended_at`, `took_ms`; `outcome` (`done`, `failed`), `changes`, `error`;
/// `from`, the client as the request said (peer, User-Agent, Access user,
/// MCP session, `_meta`); `arguments` as the chat sent them, before any mark;
/// `result` of a change that was done (a launch's session), `null`
/// otherwise; `truncated`, when a text in them was cut at [`KEPT`];
/// `answer_bytes`, the size of the whole message sent back, absent in lines
/// from before it was kept (ahjo-k1dq.1); `test`, that a test on this machine
/// made the call, absent in lines from before a test proved itself
/// (ahjo-k1dq.19).
const RECORD_VERSION: u32 = 1;

/// The record of calls, in the node's dir. Files withholds it from chats.
pub const CALLS: &str = "connector-calls.jsonl";
/// The clients seen through the door, one per line, in the node's dir.
pub(crate) const CLIENTS: &str = "connector-clients";

/// What the door keeps and whom it tells.
pub(crate) struct Door {
    /// The node the door is on, which makes a call's id unique across nodes.
    node: String,
    dir: PathBuf,
    /// Tells of new clients, when a command to tell with is configured.
    news: Option<Arc<NewClients>>,
    calls: PathBuf,
    clients: PathBuf,
    seen: Mutex<HashSet<String>>,
}

impl Door {
    /// The door of the node whose dir is `dir`, with the clients it has
    /// seen before. Called within the runtime.
    pub(crate) fn open(dir: &Path, node: &str, notify: Option<PathBuf>) -> std::io::Result<Door> {
        let clients = dir.join(CLIENTS);
        let mut seen: HashSet<String> = match std::fs::read_to_string(&clients) {
            Ok(text) => text.lines().map(str::to_owned).collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
            Err(error) => return Err(error),
        };
        let calls = dir.join(CALLS);
        let news = match notify {
            Some(command) => Some(NewClients::open(dir, calls.clone(), move |notice| {
                let command = command.clone();
                Box::pin(async move { run(&command, &notice, NOTICE_LASTS).await })
            })?),
            None => None,
        };
        // Those kept to be told may have been kept no further.
        seen.extend(news.iter().flat_map(|news| news.untold()));
        Ok(Door {
            node: node.to_owned(),
            dir: dir.to_owned(),
            news,
            calls,
            clients,
            seen: Mutex::new(seen),
        })
    }

    /// Whether the message with `headers` is a test's, run on this machine.
    /// Takes its proof out of `headers`.
    pub(super) fn take_test_proof(&self, headers: &mut HeaderMap) -> bool {
        test_proof::take(headers, &self.dir)
    }

    /// A message that is no test's came through the door to `set` with
    /// `headers`: the user is told if its client is one never seen before.
    pub(super) fn arrived(&self, set: &str, who: &str, headers: &HeaderMap) {
        let client = client(set, headers);
        {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            if !seen.insert(client.clone()) {
                return;
            }
        }
        if let Some(news) = &self.news {
            news.came(New::of(set, &client, who));
        }
        let kept = append(&self.clients, &format!("{client}\n"));
        if let Err(why) = &kept {
            eprintln!(
                "ahjo: keeping the connector client in {} failed: {why}",
                self.clients.display()
            );
        }
        eprintln!("ahjo: a new connector client: {client}");
    }

    /// `caller` ran `tool`, which `changes` something or only reads, with the
    /// arguments `args` as the chat sent them: records them whole (each text
    /// up to [`KEPT`]). The message sent back is `answer_bytes` long.
    pub(super) fn called(&self, caller: &Caller, kept_call: &Kept, answer_bytes: usize) {
        let Kept { tool, args, call } = kept_call;
        let Call {
            id,
            started,
            ok,
            changes,
            error,
            result,
        } = call;
        let (ok, changes) = (*ok, *changes);
        let set = caller.set.as_deref().unwrap_or("?");
        let outcome = if ok { "done" } else { "failed" };
        let (arguments, cut_arguments) = kept(args);
        let (result, cut_result) = result.as_ref().map_or((Value::Null, false), kept);
        let line = json!({
            "v": RECORD_VERSION,
            "id": id,
            "node": self.node,
            "build": crate::VERSION,
            "set": set,
            "tool": tool,
            "started_at": started.at.to_string(),
            "ended_at": jiff::Timestamp::now().to_string(),
            "took_ms": started.clock.elapsed().as_millis() as u64,
            "answer_bytes": answer_bytes,
            "outcome": outcome,
            "changes": changes,
            "error": error,
            "from": caller.context,
            "test": caller.is_test,
            "arguments": arguments,
            "result": result,
            "truncated": cut_arguments || cut_result,
        });
        if let Err(why) = append(&self.calls, &format!("{line}\n")) {
            eprintln!(
                "ahjo: recording a connector call in {} failed: {why}; {set} ran {tool} \
                 ({outcome}, changes: {changes}), call {id}",
                self.calls.display()
            );
        }
    }
}

/// A call through the door that has ended, held until the size of its answer
/// is known.
pub(super) struct Kept {
    pub tool: String,
    pub args: Value,
    pub call: Call,
}

/// How a call through the door went.
pub(super) struct Call {
    /// The call's own id ([`call_id`]), which a mark names, so a session's
    /// history leads back to the record.
    pub id: String,
    pub started: Started,
    pub ok: bool,
    /// It changes something; a read only looks.
    pub changes: bool,
    /// What went wrong, when it did: the error's message and code.
    pub error: Option<String>,
    /// What a change that was done answered.
    pub result: Option<Value>,
}

/// When a call began, on the wall clock and for its duration.
pub(super) struct Started {
    at: jiff::Timestamp,
    clock: std::time::Instant,
}

impl Started {
    pub fn now() -> Self {
        Self {
            at: jiff::Timestamp::now(),
            clock: std::time::Instant::now(),
        }
    }
}

impl Call {
    /// The call `id`, begun at `started`, has ended with `outcome`.
    pub fn ended(
        id: String,
        started: Started,
        changes: bool,
        outcome: Result<Option<&Value>, String>,
    ) -> Self {
        let (ok, error, result) = match outcome {
            Ok(result) => (true, None, result.filter(|_| changes).cloned()),
            Err(error) => (false, Some(error), None),
        };
        Self {
            id,
            started,
            ok,
            changes,
            error,
            result,
        }
    }
}

/// A new call's id: twelve hex digits, unique enough to find one call in
/// years of calls.
pub(crate) fn call_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(jiff::Timestamp::now().as_nanosecond() as u128);
    format!("{:012x}", hasher.finish() >> 16)
}

/// A client as the door tells clients apart: the set, the product its
/// User-Agent names without its version (an app's update is no new
/// client), and the Cloudflare Access user when the tunnel says it. Not
/// the country: ChatGPT calls from servers in many (2026-12-07: BE, NZ,
/// PL in a day), and each would be told as new.
fn client(set: &str, headers: &HeaderMap) -> String {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("-")
            .to_owned()
    };
    let agent = header("user-agent");
    let product = product_of(&agent);
    format!(
        "set={set} agent={product} user={}",
        header("cf-access-authenticated-user-email"),
    )
}

/// The product a User-Agent names, without its version: `openai-mcp` of
/// `openai-mcp/1.0.0`, or `-`.
fn product_of(agent: &str) -> &str {
    agent
        .split(['/', ' '])
        .next()
        .filter(|p| !p.is_empty())
        .unwrap_or("-")
}

/// The product a caller's `who` (its address, then its User-Agent) names.
pub(super) fn product(who: &str) -> &str {
    who.split_once(' ')
        .map_or("-", |(_, agent)| product_of(agent))
}

pub(super) fn append(path: &Path, text: &str) -> std::io::Result<()> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    // The record holds what the chats sent, which can be private.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    (&file).write_all(text.as_bytes())
}

/// Runs `command` with `notice`: an error unless it ended well in `lasts`,
/// as a notice that never ends would never be tried again. Its exit status
/// alone says whether the notice went, also when it did not read all of it.
async fn run(command: &Path, notice: &Value, lasts: Duration) -> std::io::Result<()> {
    let ran = crate::program::run(
        tokio::process::Command::new(command),
        &command.display().to_string(),
        notice.to_string().as_bytes(),
        lasts,
    )
    .await
    .map_err(std::io::Error::other)?;
    // What it says of itself is for the node's log.
    eprint!("{}", String::from_utf8_lossy(&ran.complained));
    if ran.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "it ended with {}",
            ran.status
        )))
    }
}

/// The arguments as the record keeps them: whole, but for a text longer
/// than [`KEPT`]; and whether one was cut.
fn kept(args: &Value) -> (Value, bool) {
    let mut args = args.clone();
    let cut = cut(&mut args, KEPT);
    (args, cut)
}

/// Cuts each text in `value` longer than `longest`; true if one was.
fn cut(value: &mut Value, longest: usize) -> bool {
    match value {
        Value::String(text) => match text.char_indices().nth(longest) {
            Some((at, _)) => {
                let more = text.chars().count() - longest;
                *text = format!("{}… ({more} more characters)", &text[..at]);
                true
            }
            None => false,
        },
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |any, item| cut(item, longest) | any),
        Value::Object(fields) => fields
            .values_mut()
            .fold(false, |any, field| cut(field, longest) | any),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_notice_went_only_if_its_command_ended_well_and_in_time() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = tempfile::tempdir().unwrap();
        let ends = async |name: &str, body: &str, lasts: Duration| {
            let command = scratch.path().join(name);
            std::fs::write(&command, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();
            // More than a pipe holds, so that one that reads none of it
            // ends while it is still written.
            let notice = json!({ "body": "b".repeat(1 << 20) });
            run(&command, &notice, lasts).await.is_ok()
        };
        assert!(ends("well", "cat > /dev/null", NOTICE_LASTS).await);
        assert!(ends("unread", "exit 0", NOTICE_LASTS).await);
        assert!(!ends("badly", "cat > /dev/null; exit 75", NOTICE_LASTS).await);

        // What it started ends with it.
        let started = scratch.path().join("started");
        let hangs = format!("sleep 600 & echo $! > '{}'; wait", started.display());
        assert!(!ends("never", &hangs, Duration::from_secs(1)).await);
        let pid = std::fs::read_to_string(&started).unwrap();
        let runs = || {
            // One that has ended may still wait to be collected.
            std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
                .is_ok_and(|stat| !stat.contains(") Z "))
        };
        for _ in 0..100 {
            if !runs() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("what the notifier started still runs");
    }

    #[test]
    fn the_record_keeps_a_brief_whole_and_cuts_only_a_huge_text() {
        let brief = "b".repeat(3000);
        let huge = "h".repeat(KEPT + 5);
        let (kept, cut) = kept(&json!({"brief": brief, "content": huge}));
        assert!(cut);
        assert_eq!(kept["brief"], brief);
        assert!(
            kept["content"]
                .as_str()
                .unwrap()
                .ends_with("… (5 more characters)")
        );
    }
}
