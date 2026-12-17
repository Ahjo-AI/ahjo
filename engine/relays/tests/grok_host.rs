//! Grok Build 2.0 (the unified channel) keeps a seat's turns in its own
//! session store, `agent-host/sessions/<id>/session.sqlite` (ahjo-rx62).
//! The stores here are written in the shape Grok 2.0.21 writes them.

use ahjo_relay_engine::{
    Grok, HarnessAdapter, Pointer, SeatBinding, TokenUsage, TranscriptRoots, TurnState,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, path::PathBuf};

/// One Grok 2.0 session in `root`, working in `cwd`, holding `messages`.
struct Session {
    dir: PathBuf,
    cwd: String,
}

impl Session {
    fn new(root: &Path, id: &str, cwd: &str) -> Self {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("meta.json"),
            json!({"schemaVersion": 1, "sessionId": id, "workspacePaths": [cwd]}).to_string(),
        )
        .unwrap();
        let db = Connection::open(dir.join("session.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);
             CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);",
        )
        .unwrap();
        let session = Self {
            dir,
            cwd: cwd.into(),
        };
        session.item(
            "agentHost:turnModel",
            json!({"modelId": "grok-4.7", "parameters": [
                {"id": "context", "value": "256k"},
                {"id": "reasoning_effort", "value": "low"}
            ]}),
        );
        session
    }

    fn db(&self) -> Connection {
        Connection::open(self.dir.join("session.sqlite")).unwrap()
    }

    fn item(&self, key: &str, value: Value) {
        self.db()
            .execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                (key, value.to_string()),
            )
            .unwrap();
    }

    fn blob(&self, bytes: &[u8]) -> Vec<u8> {
        let id = Sha256::digest(bytes).to_vec();
        self.db()
            .execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                (format!("agentKv:blob:{}", hex::encode(&id)), bytes),
            )
            .unwrap();
        id
    }

    /// Writes `messages` and a root naming them, with the other fields a
    /// real root carries around the list.
    fn conversation(&self, messages: &[Value]) {
        let mut root = Vec::new();
        for message in messages {
            let id = self.blob(message.to_string().as_bytes());
            root.extend([0x0a, 0x20]);
            root.extend(id);
        }
        let workspace = format!("file://{}", self.cwd);
        root.extend([0x4a, u8::try_from(workspace.len()).unwrap()]);
        root.extend(workspace.as_bytes());
        root.extend([0x50, 0x01, 0xd0, 0x01, 0xa1, 0xde, 0xcd, 0x9d, 0xa8, 0x34]);
        let root = self.blob(&root);
        let id = self.dir.file_name().unwrap().to_str().unwrap();
        self.item(
            "agentHost:sessionManifest",
            json!({"sessionId": id, "latestRootBlobIdHex": hex::encode(root)}),
        );
    }

    fn usage(&self, turns: &[(i64, i64, i64, i64)]) {
        let turns: Vec<Value> = turns
            .iter()
            .enumerate()
            .map(|(i, &(input, output, cached, created))| {
                json!({"turnNumber": i + 1, "inputTokens": input, "outputTokens": output,
                       "cachedReadTokens": cached, "cacheCreationTokens": created})
            })
            .collect();
        fs::write(
            self.dir.join("usage.json"),
            json!({"turns": turns}).to_string(),
        )
        .unwrap();
    }
}

fn system() -> Value {
    json!({"role": "system", "content": "You are an AI coding assistant."})
}

fn context() -> Value {
    json!({"role": "user", "content": "<user_info>\nShell: bash\n</user_info>"})
}

fn query(text: &str) -> Value {
    json!({"role": "user", "content": [{"type": "text", "text": format!(
        "<timestamp>Thursday, Dec 17, 2026, 1:14 PM (UTC+2)</timestamp>\n<user_query>\n{text}\n</user_query>"
    )}]})
}

fn reply(text: &str) -> Value {
    json!({"role": "assistant", "content": [
        {"type": "reasoning", "text": "", "signature": "x"},
        {"type": "text", "text": text}
    ]})
}

fn tool_call(text: &str) -> Value {
    json!({"role": "assistant", "content": [
        {"type": "text", "text": text},
        {"type": "tool-call", "toolCallId": "call-1", "toolName": "Shell", "args": {"command": "echo hi"}}
    ]})
}

fn tool_result() -> Value {
    json!({"role": "tool", "content": [
        {"type": "tool-result", "toolCallId": "call-1", "toolName": "Shell", "result": "exit: 0\n"}
    ]})
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("ahjo-rx62-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    root
}

fn pointer(text: &str, cwd: &str) -> Pointer {
    Pointer {
        text: text.into(),
        cwd: cwd.into(),
        binding: Some(SeatBinding {
            model: "grok-4.7".into(),
            effort: "low".into(),
        }),
        ..Pointer::default()
    }
}

const DONE: &str = "<<<AHJO-DONE run-id=run_1 status=ok>>>";

#[test]
fn a_grok_2_turn_is_found_by_its_folder_and_ends_at_a_reply_that_calls_no_tool() {
    let root = scratch("turn");
    let roots = TranscriptRoots {
        grok_host: root.clone(),
        ..TranscriptRoots::default()
    };
    let other = Session::new(&root, "other", "/elsewhere");
    other.conversation(&[system(), context(), query("brief")]);
    let seat = Session::new(&root, "seat", "/work");
    // A pasted brief keeps the newline it ended with.
    let brief = "Do the work.\nThen print the done line.\n";
    let mut messages = vec![system(), context(), query(brief)];
    seat.conversation(&messages);
    let pointer = pointer(brief, "/work");

    let turn = Grok.turn(&roots, &pointer, "run_1").unwrap();
    assert!(turn.consumed);
    assert_eq!(turn.state, TurnState::Pending);
    assert_eq!(turn.session_id, "seat");
    assert_eq!(turn.model, "grok-4.7");
    assert_eq!(turn.effort, "low");
    let found = turn.transcript.clone().unwrap();
    assert_eq!(found, seat.dir.join("session.sqlite"));

    // A reply that calls a tool goes on: the done line in it is not the end.
    messages.extend([tool_call(DONE), tool_result()]);
    seat.conversation(&messages);
    let turn = Grok.turn(&roots, &pointer, "run_1").unwrap();
    assert_eq!(turn.state, TurnState::Pending);

    messages.push(reply(&format!("Done.\n{DONE}")));
    seat.conversation(&messages);
    let found = Pointer {
        transcript: Some(found),
        ..pointer.clone()
    };
    let turn = Grok
        .turn(&TranscriptRoots::default(), &found, "run_1")
        .unwrap();
    assert!(matches!(turn.state, TurnState::Completed { ref text } if text.contains(DONE)));

    // Another run's done line does not end this one.
    let turn = Grok.turn(&roots, &pointer, "run_2").unwrap();
    assert_eq!(turn.state, TurnState::EndedWithoutSentinel);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_grok_2_turn_without_the_done_line_keeps_its_last_reply_and_counts_user_turns() {
    let root = scratch("ended");
    let seat = Session::new(&root, "seat", "/work");
    let path = seat.dir.join("session.sqlite");
    let found = Pointer {
        transcript: Some(path),
        ..pointer("brief", "/work")
    };
    let roots = TranscriptRoots::default();
    seat.conversation(&[system(), query("brief"), reply("Which file do you mean?")]);
    let turn = Grok.turn(&roots, &found, "run_1").unwrap();
    assert_eq!(turn.state, TurnState::EndedWithoutSentinel);
    assert_eq!(turn.last_reply, "Which file do you mean?");
    assert_eq!(turn.user_turns, 0);

    seat.conversation(&[
        system(),
        query("brief"),
        reply("Which file do you mean?"),
        query("the readme"),
    ]);
    let turn = Grok.turn(&roots, &found, "run_1").unwrap();
    assert_eq!(turn.user_turns, 1);
    assert_eq!(turn.state, TurnState::EndedWithoutSentinel);

    // A store Grok has not given a root yet holds no turn.
    let fresh = Session::new(&root, "fresh", "/work");
    let unread = Pointer {
        transcript: Some(fresh.dir.join("session.sqlite")),
        ..pointer("brief", "/work")
    };
    assert!(!Grok.turn(&roots, &unread, "run_1").unwrap().consumed);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_grok_2_completion_must_match_the_model_and_effort_dispatched() {
    let root = scratch("model");
    let seat = Session::new(&root, "seat", "/work");
    seat.conversation(&[system(), query("brief"), reply(DONE)]);
    let pointer = Pointer {
        transcript: Some(seat.dir.join("session.sqlite")),
        binding: Some(SeatBinding {
            model: "grok-4.7".into(),
            effort: "high".into(),
        }),
        ..pointer("brief", "/work")
    };
    assert!(
        Grok.turn(&TranscriptRoots::default(), &pointer, "run_1")
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn grok_2_tokens_count_the_turns_from_the_brief_on() {
    let root = scratch("tokens");
    let seat = Session::new(&root, "seat", "/work");
    seat.conversation(&[
        system(),
        context(),
        query("earlier"),
        reply("ok"),
        query("brief"),
        reply("Which one?"),
        query("the first"),
        reply(DONE),
    ]);
    seat.usage(&[(1000, 1, 0, 0), (100, 5, 40, 10), (20, 3, 0, 0)]);
    let pointer = Pointer {
        transcript: Some(seat.dir.join("session.sqlite")),
        ..pointer("brief", "/work")
    };
    assert_eq!(
        Grok.tokens_since(&pointer).unwrap(),
        TokenUsage {
            input: 70,
            cache_write: 10,
            cache_read: 40,
            output: 8
        }
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_grok_2_store_in_wal_mode_is_found_by_its_newest_write_while_grok_holds_it() {
    let root = scratch("wal");
    let seat = Session::new(&root, "seat", "/work");
    seat.conversation(&[system(), query("brief"), reply(DONE)]);
    // Grok keeps its store in WAL mode and open: what it writes stays in
    // the `-wal` and the store's own time stays old.
    let writer = seat.db();
    let mode: String = writer
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    writer.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    writer
        .execute(
            "INSERT INTO ItemTable (key, value) VALUES ('agentHost:listingProjection', '{}')",
            [],
        )
        .unwrap();
    let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for old in ["session.sqlite", "meta.json"] {
        fs::File::options()
            .write(true)
            .open(seat.dir.join(old))
            .unwrap()
            .set_modified(hour_ago)
            .unwrap();
    }
    assert!(seat.dir.join("session.sqlite-wal").is_file());
    let roots = TranscriptRoots {
        grok_host: root.clone(),
        ..TranscriptRoots::default()
    };
    let pointer = Pointer {
        not_before: Some(std::time::SystemTime::now() - std::time::Duration::from_secs(60)),
        ..pointer("brief", "/work")
    };
    let turn = Grok.turn(&roots, &pointer, "run_1").unwrap();
    assert!(
        matches!(turn.state, TurnState::Completed { .. }),
        "{turn:?}"
    );
    drop(writer);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_grok_2_store_not_yet_made_holds_no_turn() {
    let root = scratch("unmade");
    let dir = root.join("seat");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("meta.json"),
        json!({"sessionId": "seat", "workspacePaths": ["/work"]}).to_string(),
    )
    .unwrap();
    Connection::open(dir.join("session.sqlite"))
        .unwrap()
        .execute_batch("CREATE TABLE ItemTable (key TEXT, value BLOB);")
        .unwrap();
    let roots = TranscriptRoots {
        grok_host: root.clone(),
        ..TranscriptRoots::default()
    };
    let turn = Grok
        .turn(&roots, &pointer("brief", "/work"), "run_1")
        .unwrap();
    assert!(!turn.consumed);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_compacted_grok_2_session_keeps_the_brief_and_its_compaction_spends_no_query_s_turn() {
    let root = scratch("compact");
    let seat = Session::new(&root, "seat", "/work");
    // As Grok 2.0.21 leaves a session after /compact: the summary, then
    // every query kept and the replies before the compaction dropped.
    let summary = json!({"role": "user", "content": "[Previous conversation summary]: …"});
    seat.conversation(&[
        system(),
        context(),
        summary,
        query("earlier"),
        query("brief"),
        reply(DONE),
    ]);
    // Turns: earlier, the compaction, brief.
    let mut usage: Vec<Value> = [(1000, 1, 0, 0), (0, 0, 0, 0), (100, 5, 40, 10)]
        .iter()
        .enumerate()
        .map(|(i, &(input, output, cached, created))| {
            json!({"turnNumber": i + 1, "inputTokens": input, "outputTokens": output,
                   "cachedReadTokens": cached, "cacheCreationTokens": created,
                   "modelCalls": if input == 0 { 0 } else { 1 }})
        })
        .collect();
    fs::write(
        seat.dir.join("usage.json"),
        json!({"turns": usage}).to_string(),
    )
    .unwrap();
    let pointer = Pointer {
        transcript: Some(seat.dir.join("session.sqlite")),
        ..pointer("brief", "/work")
    };
    let turn = Grok
        .turn(&TranscriptRoots::default(), &pointer, "run_1")
        .unwrap();
    assert!(matches!(turn.state, TurnState::Completed { .. }));
    let spent = TokenUsage {
        input: 50,
        cache_write: 10,
        cache_read: 40,
        output: 5,
    };
    assert_eq!(Grok.tokens_since(&pointer).unwrap(), spent);
    usage.truncate(2);
    fs::write(
        seat.dir.join("usage.json"),
        json!({"turns": usage}).to_string(),
    )
    .unwrap();
    assert_eq!(
        Grok.tokens_since(&pointer).unwrap(),
        TokenUsage::default(),
        "the brief's turn has not ended"
    );
    fs::remove_dir_all(root).unwrap();
}
