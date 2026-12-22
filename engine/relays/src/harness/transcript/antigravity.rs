//! Antigravity CLI (`agy`) keeps a conversation as SQLite with protobuf
//! steps in `conversations/<id>.db`, and writes the same steps as JSON lines
//! for its agent to read back, in
//! `brain/<id>/.system_generated/logs/transcript_full.jsonl`: one row per
//! finished step, typed `USER_INPUT`, `PLANNER_RESPONSE` (the model's turn,
//! with its model, tokens, text and tool calls) and others. Those rows are
//! read here. The database is not: opening it read-only still makes SQLite
//! write its `-wal` and `-shm` files beside it.
use super::super::adapter::{Pointer, Turn, TurnState};
use super::{cwd_matches, matches_sentinel, pointer_matches, s};
use ahjo_relay_model::Effort;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

fn transcript(root: &Path, id: &str) -> PathBuf {
    root.join("brain")
        .join(id)
        .join(".system_generated/logs/transcript_full.jsonl")
}

/// The conversation a transcript belongs to, from its path.
fn conversation_id(path: &Path) -> Option<&str> {
    path.ancestors().nth(3)?.file_name()?.to_str()
}

/// Every agy data folder: the main one, and those beside it of accounts that
/// run in their own (`agy --app_data_dir=agy-<account>`).
fn data_folders(root: &Path) -> Vec<PathBuf> {
    let beside = root.parent().map(fs::read_dir);
    let mut folders = vec![root.to_owned()];
    folders.extend(
        beside
            .into_iter()
            .flatten()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("agy-"))
            .map(|entry| entry.path())
            .filter(|path| path != root && path.is_dir()),
    );
    folders
}

/// Transcripts of the conversations that may hold the pointer: those the
/// pane's processes have open (their `presence/<id>.lock`), and those agy
/// records for `cwd`. `cache/last_conversations.json` names the newest
/// conversation of each folder when it starts; `conversation_metadata.json`
/// names every conversation as of the last interactive start.
pub(super) fn session_files(root: &Path, cwd: &Path, pid: Option<u32>) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for root in data_folders(root) {
        files.extend(files_in(&root, cwd, pid)?);
    }
    Ok(files)
}

fn files_in(root: &Path, cwd: &Path, pid: Option<u32>) -> io::Result<Vec<PathBuf>> {
    let mut ids = pid
        .map(|pid| held_in(root, pid, Path::new("/proc")))
        .unwrap_or_default();
    let cache = root.join("cache");
    if let Some(last) = read_json(&cache.join("last_conversations.json"))?
        && let Some(folders) = last.as_object()
    {
        for (folder, id) in folders {
            if cwd_matches(folder, cwd)
                && let Some(id) = id.as_str()
            {
                ids.insert(id.to_owned());
            }
        }
    }
    if let Some(known) = read_json(&cache.join("conversation_metadata.json"))?
        && let Some(conversations) = known["conversations"].as_object()
    {
        for (id, entry) in conversations {
            let folders = entry["summary"]["WorkspaceURIs"].as_array();
            if folders.into_iter().flatten().any(|uri| {
                uri.as_str()
                    .and_then(|uri| uri.strip_prefix("file://"))
                    .is_some_and(|folder| cwd_matches(&percent_decoded(folder), cwd))
            }) {
                ids.insert(id.clone());
            }
        }
    }
    Ok(ids
        .iter()
        .filter(|id| !id.is_empty() && !id.contains(['/', '\\']) && *id != "..")
        .map(|id| transcript(root, id))
        .filter(|path| path.is_file())
        .collect())
}

fn read_json(path: &Path) -> io::Result<Option<Value>> {
    match fs::read(path) {
        // agy rewrites these whole; a half-written one is read next time.
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = text
                .get(i + 1..i + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The conversations `pid` and its descendants hold open: agy keeps
/// `presence/<id>.lock` open for the conversation on its screen. The pane's
/// own process is usually the shell that started agy. Its data folder may be
/// any of [`data_folders`].
pub(crate) fn held(root: &Path, pid: u32) -> BTreeSet<String> {
    data_folders(root)
        .iter()
        .flat_map(|root| held_in(root, pid, Path::new("/proc")))
        .collect()
}
#[cfg(not(target_os = "linux"))]
fn held_in(_root: &Path, _pid: u32, _proc: &Path) -> BTreeSet<String> {
    BTreeSet::new()
}

#[cfg(target_os = "linux")]
fn held_in(root: &Path, pid: u32, proc: &Path) -> BTreeSet<String> {
    let presence = root.join("presence");
    let mut found = BTreeSet::new();
    let mut queue = vec![pid];
    let mut seen = BTreeSet::new();
    while let Some(pid) = queue.pop() {
        if !seen.insert(pid) || seen.len() > 256 {
            continue;
        }
        let base = proc.join(pid.to_string());
        for fd in fs::read_dir(base.join("fd"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if let Ok(path) = fs::read_link(fd.path())
                && path.parent() == Some(presence.as_path())
                && let Some(id) = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_suffix(".lock"))
            {
                found.insert(id.to_owned());
            }
        }
        for task in fs::read_dir(base.join("task"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let children = fs::read_to_string(task.path().join("children")).unwrap_or_default();
            queue.extend(
                children
                    .split_whitespace()
                    .filter_map(|c| c.parse::<u32>().ok()),
            );
        }
    }
    found
}

/// What the user typed, without the `<USER_REQUEST>` wrapper and the
/// metadata agy appends.
pub(crate) fn said(content: &str) -> &str {
    content
        .strip_prefix("<USER_REQUEST>\n")
        .and_then(|rest| rest.split_once("\n</USER_REQUEST>"))
        .map_or(content, |(said, _)| said)
}

/// The effort a model id names at its end: `gemini-4-hydrogen-high`.
fn effort_of(model: &str) -> &str {
    model
        .rsplit_once('-')
        .filter(|(_, suffix)| suffix.parse::<Effort>().is_ok_and(|e| !e.is_unset()))
        .map_or("", |(_, suffix)| suffix)
}

/// Reads one conversation. The turn has ended at a model response that
/// calls no tool, unless a command it started still runs in the background;
/// one that calls a tool goes on.
pub(super) fn read_antigravity(
    path: &Path,
    rows: &[Value],
    pointer: &Pointer,
    sentinel: &str,
) -> io::Result<Turn> {
    let Some(id) = conversation_id(path) else {
        return Ok(Turn::default());
    };
    let mut turn = Turn::default();
    // Commands agy left running as background tasks, by task id, until a
    // system message from the task says it is done.
    let mut background = BTreeSet::new();
    for row in rows {
        match s(row, "type") {
            "GENERIC" if s(row, "status") == "RUNNING" => {
                if let Some((_, rest)) =
                    s(row, "content").split_once("background task with task id: ")
                    && let Some(task) = rest.split_whitespace().next()
                {
                    background.insert(task.to_owned());
                }
            }
            "SYSTEM_MESSAGE" => {
                let said = s(row, "content");
                background.retain(|task: &String| !said.contains(&format!("sender={task} ")));
                if turn.state == TurnState::BackgroundWork && background.is_empty() {
                    turn.state = TurnState::Pending;
                }
            }
            "USER_INPUT" => {
                if pointer_matches(said(s(row, "content")), &pointer.text) {
                    turn = Turn {
                        consumed: true,
                        session_id: id.into(),
                        ..Turn::default()
                    };
                } else if turn.consumed {
                    turn.user_turns += 1;
                    turn.state = TurnState::EndedWithoutSentinel;
                }
            }
            "PLANNER_RESPONSE" if turn.consumed => {
                let model = s(row, "model");
                if !model.is_empty() {
                    if !turn.model.is_empty() && turn.model != model {
                        return Err(super::changed("Antigravity model changed"));
                    }
                    turn.model = model.into();
                    turn.effort = effort_of(model).into();
                }
                let calls_tools = row["tool_calls"]
                    .as_array()
                    .is_some_and(|calls| !calls.is_empty());
                let said = s(row, "content");
                if !said.is_empty() {
                    said.clone_into(&mut turn.last_reply);
                }
                turn.state = if calls_tools || said.is_empty() {
                    TurnState::Pending
                } else if matches_sentinel(said, sentinel) {
                    return Ok(Turn {
                        state: TurnState::Completed { text: said.into() },
                        ..turn
                    });
                } else if background.is_empty() {
                    TurnState::EndedWithoutSentinel
                } else {
                    TurnState::BackgroundWork
                };
            }
            _ => {}
        }
    }
    Ok(turn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_is_the_text_inside_its_wrapper() {
        assert_eq!(
            said(
                "<USER_REQUEST>\nhello\nthere\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: now.\n</ADDITIONAL_METADATA>"
            ),
            "hello\nthere"
        );
        assert_eq!(said("plain"), "plain");
        assert_eq!(effort_of("gemini-4-hydrogen-xhigh"), "xhigh");
        assert_eq!(effort_of("gemini-4-hydrogen"), "");
        assert_eq!(percent_decoded("/tmp/a%20b"), "/tmp/a b");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_conversation_held_in_an_accounts_own_data_folder_is_seen() {
        let dir = std::env::temp_dir().join(format!("ahjo-twnd-held-{}", std::process::id()));
        let presence = dir.join("agy-own/presence");
        std::fs::create_dir_all(&presence).unwrap();
        // This process holds the lock, as a pane's agy does.
        let lock = std::fs::File::create(presence.join("c0ffee.lock")).unwrap();
        let main = dir.canonicalize().unwrap().join("antigravity-cli");
        assert_eq!(
            held(&main, std::process::id()),
            BTreeSet::from(["c0ffee".to_owned()])
        );
        drop(lock);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_pane_holds_the_conversation_its_agy_has_open_under_its_shell() {
        let dir = std::env::temp_dir().join(format!("ahjo-z81-held-{}", std::process::id()));
        let root = dir.join("agy");
        let proc = dir.join("proc");
        std::fs::create_dir_all(root.join("presence")).unwrap();
        // The pane runs a shell (10), whose child (11) is agy.
        for (pid, children) in [(10, "11 "), (11, "")] {
            let task = proc.join(format!("{pid}/task/{pid}"));
            std::fs::create_dir_all(&task).unwrap();
            std::fs::create_dir_all(proc.join(format!("{pid}/fd"))).unwrap();
            std::fs::write(task.join("children"), children).unwrap();
        }
        std::os::unix::fs::symlink(root.join("presence/c0ffee.lock"), proc.join("11/fd/7"))
            .unwrap();
        std::os::unix::fs::symlink(root.join("cli.log"), proc.join("11/fd/8")).unwrap();
        assert_eq!(
            held_in(&root, 10, &proc),
            BTreeSet::from(["c0ffee".to_owned()])
        );
        assert!(held_in(&root, 12, &proc).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
