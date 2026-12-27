//! What the connectors' door (`[node] connectors`) keeps. Every call through
//! it is recorded with its arguments, reads too, one JSON line in
//! `connector-calls.jsonl` in the node's dir: what the chats ask for is the
//! material for tuning the connectors (ahjo-8zt8, AH77).
//!
//! A client never seen through the door before (its set, the product its
//! User-Agent names, and the Cloudflare Access user when the tunnel says it)
//! is kept in `connector-clients` on its first message of any kind, and said
//! in the node's log; the command `on_new_client` names, if any, is run for it
//! once, beside the call. Nothing here is mailed to the user: a call that
//! could not be recorded is said in the node's log too.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use axum::http::HeaderMap;
use serde_json::{Value, json};

use super::rpc::Caller;

/// The longest text of one argument the record keeps: a brief or a page
/// whole, a large file's content cut.
const KEPT: usize = 64 << 10;

/// The longest the command run for a new client may take.
const ON_NEW_CLIENT_LASTS: Duration = Duration::from_secs(120);

/// The shape of a line in the record, raised when a field changes meaning
/// or goes; a new field leaves it. Fields (ahjo-8zt8.6): `v`;
/// `id`, unique with `node`; `build`, the node's version, which fixes the
/// tool sets and instructions the chat saw; `set` and `tool`; `started_at`,
/// `ended_at`, `took_ms`; `outcome` (`done`, `failed`), `changes`, `error`;
/// `from`, the client as the request said (peer, User-Agent, Access user,
/// MCP session, `_meta`); `arguments` as the chat sent them, before any mark;
/// `result` of a change that was done (a launch's session), `null`
/// otherwise; `truncated`, when a text in them was cut at [`KEPT`];
/// `answer_bytes`, the size of the whole message sent back, absent in lines
/// from before it was kept (ahjo-k1dq.1). Some lines of version 1 also have
/// `test`, that a test on this machine made the call (ahjo-k1dq.19).
const RECORD_VERSION: u32 = 2;

/// The record of calls, in the node's dir. Files withholds it from chats.
pub const CALLS: &str = "connector-calls.jsonl";
/// The clients seen through the door, one per line, in the node's dir.
pub(crate) const CLIENTS: &str = "connector-clients";

/// What the door keeps.
pub(crate) struct Door {
    /// The node the door is on, which makes a call's id unique across nodes.
    node: String,
    calls: PathBuf,
    clients: PathBuf,
    /// Run for each new client.
    on_new_client: Option<PathBuf>,
    seen: Mutex<HashSet<String>>,
}

impl Door {
    /// The door of the node whose dir is `dir`, with the clients it has
    /// seen before.
    pub(crate) fn open(
        dir: &Path,
        node: &str,
        on_new_client: Option<PathBuf>,
    ) -> std::io::Result<Door> {
        let clients = dir.join(CLIENTS);
        let seen: HashSet<String> = match std::fs::read_to_string(&clients) {
            Ok(text) => text.lines().map(str::to_owned).collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
            Err(error) => return Err(error),
        };
        Ok(Door {
            node: node.to_owned(),
            calls: dir.join(CALLS),
            clients,
            on_new_client,
            seen: Mutex::new(seen),
        })
    }

    /// A message came through the door to `set` with `headers`: its client is
    /// kept, said in the node's log and given to the command for new ones, if
    /// it is one never seen before. Called within the runtime.
    pub(super) fn arrived(&self, set: &str, headers: &HeaderMap) {
        let client = client(set, headers);
        {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            if !seen.insert(client.clone()) {
                return;
            }
        }
        let kept = append(&self.clients, &format!("{client}\n"));
        if let Err(why) = &kept {
            eprintln!(
                "ahjo: keeping the connector client in {} failed: {why}",
                self.clients.display()
            );
        }
        eprintln!("ahjo: a new connector client: {client}");
        if let Some(command) = self.on_new_client.clone() {
            let user = header(headers, "cf-access-authenticated-user-email");
            let new = json!({
                "kind": "new_client",
                "set": set,
                "client": product_of(header(headers, "user-agent").unwrap_or("-")),
                "user": user,
                "at": jiff::Timestamp::now().to_string(),
                "calls": self.calls,
            });
            tokio::spawn(async move {
                if let Err(why) = run(&command, &new).await {
                    eprintln!("ahjo: the command for a new connector client failed: {why}");
                }
            });
        }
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
/// PL in a day), and each would be kept as new.
fn client(set: &str, headers: &HeaderMap) -> String {
    let product = product_of(header(headers, "user-agent").unwrap_or("-"));
    let user = header(headers, "cf-access-authenticated-user-email").unwrap_or("-");
    format!("set={set} agent={product} user={user}")
}

/// What the header `name` says, if anything.
fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let said = headers.get(name)?.to_str().ok()?.trim();
    (!said.is_empty()).then_some(said)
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

fn append(path: &Path, text: &str) -> std::io::Result<()> {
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

/// Runs `command` with `new` on its stdin: an error unless it ended well.
async fn run(command: &Path, new: &Value) -> Result<(), String> {
    let name = command.display().to_string();
    let ran = crate::program::run(
        tokio::process::Command::new(command),
        &name,
        new.to_string().as_bytes(),
        ON_NEW_CLIENT_LASTS,
    )
    .await?;
    // What it says of itself is for the node's log.
    eprint!("{}", String::from_utf8_lossy(&ran.complained));
    match ran.status.success() {
        true => Ok(()),
        false => Err(format!("{name} ended with {}", ran.status)),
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
