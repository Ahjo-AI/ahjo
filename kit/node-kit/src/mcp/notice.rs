//! What the connectors' door (`[node] connectors`) keeps and tells the
//! user. Every call through it is recorded with its arguments, reads too,
//! one JSON line in `connector-calls.jsonl` in the node's dir: what the chats
//! ask for is the material for tuning the connectors (ahjo-8zt8, AH77). A
//! change the user asks for in a chat is routine and is not mailed (Perttu, 2026-12-06: "Only mail me if I need to do something
//! or really know something"). The configured command is run, with `{kind:
//! "connector_write", subject, body}` on stdin as `[relays] notify_command`
//! is, only for:
//!
//! - a tool the set names in [`super::sets::ToolSet::alerts`], such as
//!   launching or steering an agent;
//! - a client never seen through the door before (its set, the product its
//!   User-Agent names, and the Cloudflare Access user when the tunnel says
//!   it), on its first message of any kind: a stolen
//!   connector credential used from another client is told at once, even if
//!   it only reads; the clients seen are kept in `connector-clients`;
//! - a write that could not be recorded.
//!
//! A notice runs beside the call and never holds it up; one that fails is
//! said in the node's log.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;

use axum::http::HeaderMap;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::rpc::Caller;

/// The longest text of one argument a mail shows.
const ARGUMENT: usize = 300;
/// The longest the arguments are shown in a mail in all.
const ARGUMENTS: usize = 2000;
/// The longest text of one argument the record keeps: a brief or a page
/// whole, a large file's content cut.
const KEPT: usize = 64 << 10;

/// The shape of a line in the record, raised when a field changes meaning
/// or goes; a new field leaves it. Fields, version 1 (ahjo-8zt8.6): `v`;
/// `id`, unique with `node`; `build`, the node's version, which fixes the
/// tool sets and instructions the chat saw; `set` and `tool`; `started_at`,
/// `ended_at`, `took_ms`; `outcome` (`done`, `failed`), `changes`, `error`;
/// `from`, the client as the request said (peer, User-Agent, Access user,
/// MCP session, `_meta`); `arguments` as the chat sent them, before any mark;
/// `result` of a change that was done (a launch's session), `null`
/// otherwise; `truncated`, when a text in them was cut at [`KEPT`].
const RECORD_VERSION: u32 = 1;

/// The record of calls, in the node's dir.
pub(crate) const CALLS: &str = "connector-calls.jsonl";
/// The clients seen through the door, one per line, in the node's dir.
pub(crate) const CLIENTS: &str = "connector-clients";

/// What the door keeps and whom it tells.
pub(crate) struct Door {
    /// The node the door is on, which makes a call's id unique across nodes.
    node: String,
    notify: Option<PathBuf>,
    calls: PathBuf,
    clients: PathBuf,
    seen: Mutex<HashSet<String>>,
}

impl Door {
    /// The door of the node whose dir is `dir`, with the clients it has
    /// seen before.
    pub(crate) fn open(dir: &Path, node: &str, notify: Option<PathBuf>) -> std::io::Result<Door> {
        let clients = dir.join(CLIENTS);
        let seen = match std::fs::read_to_string(&clients) {
            Ok(text) => text.lines().map(str::to_owned).collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
            Err(error) => return Err(error),
        };
        Ok(Door {
            node: node.to_owned(),
            notify,
            calls: dir.join(CALLS),
            clients,
            seen: Mutex::new(seen),
        })
    }

    /// A message came through the door to `set` with `headers`: tells the
    /// user if its client is one never seen before.
    pub(super) fn arrived(&self, set: &str, who: &str, headers: &HeaderMap) {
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
        self.tell(
            format!("Ahjo: a new client is using the {set} connector"),
            format!(
                "A client the node has not seen before sent its first message to the {set} \
                 connector: {client}, from {who}.\n\n\
                 If you just connected a chat app or it updated, this is it and nothing \
                 needs doing. If not, someone may be using a stolen connector credential: \
                 turn the connector off (Cloudflare Access or the tunnel) and look at {}.",
                self.calls.display()
            ),
        );
    }

    /// `caller` ran `tool`, which `changes` something or only reads, with the
    /// arguments `args` as the chat sent them: records them whole (each text
    /// up to [`KEPT`]), and tells the user, with them [`shown`], if `alert`,
    /// or if a change could not be recorded.
    pub(super) fn called(
        &self,
        caller: &Caller,
        tool: &str,
        args: &Value,
        call: Call,
        alert: bool,
    ) {
        let Call {
            id,
            started,
            ok,
            changes,
            error,
            result,
        } = call;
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
            "outcome": outcome,
            "changes": changes,
            "error": error,
            "from": caller.context,
            "arguments": arguments,
            "result": result,
            "truncated": cut_arguments || cut_result,
        });
        let recorded = append(&self.calls, &format!("{line}\n"));
        if let Err(why) = &recorded {
            eprintln!(
                "ahjo: recording a connector call in {} failed: {why}",
                self.calls.display()
            );
        }
        if !alert && (recorded.is_ok() || !changes) {
            return;
        }
        let unrecorded = match recorded {
            Ok(()) => String::new(),
            Err(why) => format!(
                "\n\nIt could not be recorded in {} ({why}), so it is mailed instead.",
                self.calls.display()
            ),
        };
        self.tell(
            format!("Ahjo: the {set} connector ran {tool}"),
            format!(
                "The {set} connector ran {tool} on the node ({outcome}), from {}.\n\n\
                 Arguments:\n{}\n\n\
                 If you did not ask for this in a chat, stop what it started and look at the \
                 conversation it came from.{unrecorded}",
                caller.who,
                shown(args),
            ),
        );
    }

    fn tell(&self, subject: String, body: String) {
        let Some(command) = self.notify.clone() else {
            return;
        };
        let notice = json!({ "kind": "connector_write", "subject": subject, "body": body });
        tokio::spawn(async move {
            if let Err(why) = run(&command, &notice).await {
                eprintln!("ahjo: notice {} failed: {why}", command.display());
            }
        });
    }
}

/// How a call through the door went, and whether it is told.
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
pub(super) fn call_id() -> String {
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

async fn run(command: &Path, notice: &Value) -> std::io::Result<()> {
    let mut child = tokio::process::Command::new(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(false)
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(notice.to_string().as_bytes()).await?;
    }
    let status = child.wait().await?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("it ended with {status}")))
    }
}

/// The arguments as a notice shows them: each long text cut, the whole cut.
pub(super) fn shown(args: &Value) -> String {
    let mut args = args.clone();
    cut(&mut args, ARGUMENT);
    let text = serde_json::to_string_pretty(&args).unwrap_or_default();
    match text.char_indices().nth(ARGUMENTS) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

/// The arguments as the record keeps them: whole, but for a text longer
/// than [`KEPT`].
/// The arguments as the record keeps them, and whether a text was cut.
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
        let brief = "b".repeat(ARGUMENT * 10);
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

    #[test]
    fn long_arguments_are_cut() {
        let long = "x".repeat(ARGUMENT + 5);
        let text = shown(&json!({"path": "/srv/a.md", "content": long}));
        assert!(text.contains("/srv/a.md"), "{text}");
        assert!(text.contains("… (5 more characters)"), "{text}");
        let many: Vec<String> = (0..100).map(|i| format!("{i:0>40}")).collect();
        assert!(shown(&json!(many)).chars().count() <= ARGUMENTS + 1);
    }
}
