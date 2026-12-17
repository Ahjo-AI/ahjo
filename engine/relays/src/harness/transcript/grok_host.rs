//! Grok Build 2.0 (its unified channel) keeps each session in
//! `$GROK_HOME/agent-host/sessions/<id>/` and no longer writes 1.x's
//! `updates.jsonl`. `meta.json` names the session and the folders it works
//! in; `session.sqlite` holds the conversation as content-addressed blobs,
//! the root blob listing the message blobs in order and each message a JSON
//! `{role, content}`; `ItemTable` holds the root's id and the turn's model
//! and effort; `usage.json` holds the tokens of each turn that ended.
//!
//! A turn ends with an assistant message that calls no tool: Grok runs the
//! next model call only to answer a tool call, and saves a reply only whole
//! (watched on 2.0.21: an 18 s streamed reply reached the store at once,
//! with its turn in `usage.json`). Compaction keeps every query, the brief
//! too, drops the replies before it and records a turn of no model call.

use super::super::adapter::{Pointer, TokenUsage, Turn, TurnState};
use super::{changed, cwd_matches, matches_sentinel, pointer_matches, s, text};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// The file a session's turns are read from, beside its `meta.json`.
pub(super) const STORE: &str = "session.sqlite";

/// Whether `path` is a Grok 2.0 session store rather than a 1.x
/// `updates.jsonl`.
pub(in crate::harness) fn is_store(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == STORE)
}

/// The stores of the sessions whose `meta.json` names `cwd` among its
/// folders.
pub(super) fn session_files(root: &Path, cwd: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir = entry.path();
        let Ok(bytes) = fs::read(dir.join("meta.json")) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let here = meta["workspacePaths"].as_array().is_some_and(|paths| {
            paths
                .iter()
                .filter_map(Value::as_str)
                .any(|path| cwd_matches(path, cwd))
        });
        if here && dir.join(STORE).is_file() {
            out.push(dir.join(STORE));
        }
    }
    Ok(out)
}

/// How large the session's store is and when it was last written, to tell
/// that the agent is still at work: SQLite writes to its `-wal` until a
/// checkpoint, so the store's own size and time can stay as they were.
pub(in crate::harness) fn stamp(store: &Path) -> io::Result<(u64, Option<SystemTime>)> {
    let mut wal = store.as_os_str().to_owned();
    wal.push("-wal");
    let wal = fs::metadata(PathBuf::from(wal)).map_or(0, |m| m.len());
    Ok((fs::metadata(store)?.len() + wal, modified(store).ok()))
}

/// When the session was last written: SQLite writes to its `-wal` until a
/// checkpoint, so the store's own time can be older than its last turn.
pub(super) fn modified(store: &Path) -> io::Result<SystemTime> {
    let mut newest = fs::metadata(store)?.modified()?;
    let mut wal = store.as_os_str().to_owned();
    wal.push("-wal");
    let beside = [PathBuf::from(wal), store.with_file_name("meta.json")];
    for path in beside {
        if let Ok(time) = fs::metadata(&path).and_then(|m| m.modified()) {
            newest = newest.max(time);
        }
    }
    Ok(newest)
}

/// One session as its store holds it now.
struct Session {
    id: String,
    model: String,
    effort: String,
    messages: Vec<Value>,
}

fn unreadable(what: &str, error: impl std::fmt::Display) -> io::Error {
    changed(&format!("Grok session store: {what}: {error}"))
}

/// Reads the session's messages in order, in one read transaction so the
/// root and the messages it names are of one moment. `None` while Grok has
/// not yet made its tables, written its first root, or every message it
/// names.
fn open(store: &Path) -> io::Result<Option<Session>> {
    let mut db = Connection::open_with_flags(
        store,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| unreadable("open", e))?;
    db.busy_timeout(Duration::from_secs(2))
        .map_err(|e| unreadable("open", e))?;
    let db = db.transaction().map_err(|e| unreadable("read", e))?;
    let tables: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN ('ItemTable', 'cursorDiskKV')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| unreadable("tables", e))?;
    if tables < 2 {
        return Ok(None);
    }
    let item = |key: &str| -> io::Result<Option<Value>> {
        let found: Option<String> = db
            .query_row("SELECT value FROM ItemTable WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|e| unreadable(key, e))?;
        Ok(found.and_then(|text| serde_json::from_str(&text).ok()))
    };
    let blob = |id: &[u8]| -> io::Result<Option<Vec<u8>>> {
        let key = format!("agentKv:blob:{}", hex::encode(id));
        db.query_row(
            "SELECT value FROM cursorDiskKV WHERE key = ?1",
            [key],
            |row| row.get::<_, Option<Vec<u8>>>(0),
        )
        .optional()
        .map(Option::flatten)
        .map_err(|e| unreadable("blob", e))
    };
    let Some(manifest) = item("agentHost:sessionManifest")? else {
        return Ok(None);
    };
    let id = s(&manifest, "sessionId").to_owned();
    if id.is_empty() {
        return Err(changed("Grok session has no native session identity"));
    }
    let Ok(root) = hex::decode(s(&manifest, "latestRootBlobIdHex")) else {
        return Ok(None);
    };
    let Some(root) = blob(&root)? else {
        return Ok(None);
    };
    let mut messages = Vec::new();
    for message in message_ids(&root)? {
        let Some(bytes) = blob(message)? else {
            return Ok(None);
        };
        messages.push(serde_json::from_slice(&bytes).map_err(|e| unreadable("message", e))?);
    }
    let (mut model, mut effort) = (String::new(), String::new());
    if let Some(turn) = item("agentHost:turnModel")? {
        model = s(&turn, "modelId").to_owned();
        effort = turn["parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| s(p, "id") == "reasoning_effort")
            .map(|p| s(p, "value").to_owned())
            .unwrap_or_default();
    }
    Ok(Some(Session {
        id,
        model,
        effort,
        messages,
    }))
}

/// The root blob is a protocol buffer whose field 1 repeats each message
/// blob's 32-byte id, in conversation order.
fn message_ids(root: &[u8]) -> io::Result<Vec<&[u8]>> {
    fn varint(bytes: &[u8], at: &mut usize) -> io::Result<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *bytes
                .get(*at)
                .ok_or_else(|| changed("Grok session root ends inside a field"))?;
            *at += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err(changed("Grok session root has an overlong number"))
    }
    let mut ids = Vec::new();
    let mut at = 0;
    while at < root.len() {
        let key = varint(root, &mut at)?;
        let skip = match key & 7 {
            0 => {
                varint(root, &mut at)?;
                0
            }
            1 => 8,
            5 => 4,
            2 => usize::try_from(varint(root, &mut at)?)
                .map_err(|_| changed("Grok session root field is too long"))?,
            _ => return Err(changed("Grok session root is not in the known shape")),
        };
        let end = at
            .checked_add(skip)
            .filter(|&end| end <= root.len())
            .ok_or_else(|| changed("Grok session root ends inside a field"))?;
        if key == (1 << 3 | 2) {
            if skip != 32 {
                return Err(changed("Grok session root names a message oddly"));
            }
            ids.push(&root[at..end]);
        }
        at = end;
    }
    Ok(ids)
}

/// What the user sent, for a message Grok wraps as
/// `<timestamp>…</timestamp>\n<user_query>\n…\n</user_query>`. Grok's own
/// context messages (`<user_info>`) are not queries.
fn query(message: &Value) -> Option<String> {
    if s(message, "role") != "user" {
        return None;
    }
    let all = text(&message["content"]);
    let (_, rest) = all.split_once("<user_query>\n")?;
    let (body, _) = rest.rsplit_once("</user_query>")?;
    Some(body.strip_suffix('\n').unwrap_or(body).to_owned())
}

fn is_pointer(said: &str, pointer: &str) -> bool {
    pointer_matches(said, pointer) || said.trim_end() == pointer.trim_end()
}

fn calls_tool(message: &Value) -> bool {
    message["content"]
        .as_array()
        .is_some_and(|parts| parts.iter().any(|p| s(p, "type") == "tool-call"))
}

pub(super) fn read(store: &Path, pointer: &Pointer, sentinel: &str) -> io::Result<Turn> {
    let Some(session) = open(store)? else {
        return Ok(Turn::default());
    };
    let mut turn = Turn::default();
    let mut answer = String::new();
    for message in &session.messages {
        if let Some(said) = query(message) {
            if is_pointer(&said, &pointer.text) {
                answer.clear();
                turn = Turn {
                    consumed: true,
                    session_id: session.id.clone(),
                    model: session.model.clone(),
                    effort: session.effort.clone(),
                    ..Turn::default()
                };
            } else if turn.consumed {
                turn.user_turns += 1;
                answer.clear();
                turn.state = TurnState::EndedWithoutSentinel;
            }
            continue;
        }
        if !turn.consumed || s(message, "role") != "assistant" {
            continue;
        }
        let said = text(&message["content"]);
        answer.push_str(&said);
        if calls_tool(message) {
            turn.state = TurnState::Pending;
            continue;
        }
        // The done line ends the turn only in the reply that ends it.
        if matches_sentinel(&said, sentinel) {
            turn.state = TurnState::Completed {
                text: answer.clone(),
            };
            return Ok(turn);
        }
        if !said.is_empty() {
            turn.last_reply = said;
        }
        turn.state = TurnState::EndedWithoutSentinel;
    }
    Ok(turn)
}

/// The tokens of the turns from the last one that took `pointer` on.
/// `usage.json` lists the turns that ended in order, one for each query and
/// one of no model call for each compaction, which belongs to no query.
pub(in crate::harness) fn tokens(store: &Path, pointer: &str) -> io::Result<TokenUsage> {
    let Some(session) = open(store)? else {
        return Ok(TokenUsage::default());
    };
    let queries: Vec<String> = session.messages.iter().filter_map(query).collect();
    let Some(before) = queries.iter().rposition(|said| is_pointer(said, pointer)) else {
        return Ok(TokenUsage::default());
    };
    let usage = match fs::read(store.with_file_name("usage.json")) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(|e| unreadable("usage", e))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(TokenUsage::default());
        }
        Err(error) => return Err(error),
    };
    let num = |v: &Value, key: &str| v[key].as_i64().unwrap_or(0);
    let mut total = TokenUsage::default();
    let queried = usage["turns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|turn| {
            turn.get("modelCalls")
                .is_none_or(|calls| calls.as_i64() != Some(0))
        });
    for turn in queried.skip(before) {
        // `inputTokens` already includes the cache, as in 1.x.
        let cache_read = num(turn, "cachedReadTokens");
        let cache_write = num(turn, "cacheCreationTokens");
        total.add(TokenUsage {
            input: (num(turn, "inputTokens") - cache_read - cache_write).max(0),
            cache_write,
            cache_read,
            output: num(turn, "outputTokens"),
        });
    }
    Ok(total)
}
