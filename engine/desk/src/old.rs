//! A desk as the program before Ahjo Desk kept it, brought in and written
//! back: one project's asks in the file `state.json`, and the files that came
//! with answers in `attachments/ID/`.
//!
//! An ask is brought as one record, at the change number it had: its rounds
//! as this desk reads them, and beside them the ask as it was, whole. Writing
//! it back starts from that and adds what was recorded since, so a field this
//! desk does not know, or one that was empty and not left out, comes back as
//! it was.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_desk_model::{Answer, Comment, Copied, Dropped, JobCheck, Media, Posted, Round, Target};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::copies::{read as hash, synced, written};
use crate::store::{Desk, Record, Store, Taken, content, failed, next_number, stopped_check};
use crate::{Copies, Lack};

const STATE: &str = "state.json";
const ATTACHED: &str = "attachments";

/// What a record of an ask brought in holds.
#[derive(Serialize, Deserialize)]
pub(crate) struct Came {
    /// Oldest first.
    pub rounds: Vec<Round>,
    /// The files that came with its answers, by what each was called there.
    pub files: BTreeMap<String, Copied>,
    /// The ask as it was.
    was: Map<String, Value>,
}

struct OldAsk {
    id: String,
    bead: String,
    change: i64,
    at: String,
    came: Came,
}

/// A desk of the program before, read and not yet brought in.
pub struct Old {
    folder: PathBuf,
    /// The SHA-256 of its file.
    source: String,
    next: i64,
    change: i64,
    readers: BTreeMap<String, i64>,
    /// What of its file no ask holds.
    rest: Map<String, Value>,
    asks: Vec<OldAsk>,
    unknown: BTreeMap<String, usize>,
}

/// What still waited to be passed on there.
struct Waits<'a> {
    ask: &'a str,
    to: Target,
    /// The change it comes from.
    change: i64,
    text: &'a str,
    reopen: bool,
}

/// What was brought in.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub asks: usize,
    pub rounds: usize,
    /// What still waited to be passed on, which this desk now does.
    pub waiting: usize,
    /// The fields this desk has no place for, with how often each is there:
    /// it keeps them, shows them nowhere, and writes them back.
    pub unknown: BTreeMap<String, usize>,
    /// The files of answers that are not there.
    pub lacks: Vec<Lack>,
}

impl Old {
    /// Reads the desk in `folder`, and changes nothing there. `user` is who
    /// answers on it.
    pub fn read(folder: &Path, user: &str) -> Result<Old, Error> {
        let path = folder.join(STATE);
        let bad = |why: String| Error::new("bad_desk", format!("{}: {why}", path.display()));
        let text = fs::read(&path).map_err(|error| bad(error.to_string()))?;
        let mut state: Map<String, Value> =
            serde_json::from_slice(&text).map_err(|error| bad(error.to_string()))?;
        let number = |name: &str| {
            let number = state.get(name).and_then(Value::as_i64);
            number.ok_or_else(|| bad(format!("{name} is no number")))
        };
        let (next, change) = (number("next")?, number("sequence")?);
        let readers = serde_json::from_value(state.get("cursors").cloned().unwrap_or(json!({})));
        let readers = readers.map_err(|error| bad(format!("cursors: {error}")))?;
        let Some(Value::Object(held)) = state.remove("asks") else {
            return Err(bad("it holds no asks".into()));
        };

        let mut unknown = BTreeMap::new();
        for name in state.keys() {
            if !["next", "sequence", "cursors", "outbox", "brain"].contains(&name.as_str()) {
                *unknown.entry(name.clone()).or_default() += 1;
            }
        }
        let mut asks = Vec::new();
        let mut changes = BTreeSet::new();
        for (id, ask) in held {
            let ask = OldAsk::read(&id, ask, user, &mut unknown)
                .map_err(|why| bad(format!("{id}: {why}")))?;
            if !changes.insert(ask.change) {
                return Err(bad(format!("two asks are at change {}", ask.change)));
            }
            asks.push(ask);
        }
        Ok(Old {
            folder: folder.to_owned(),
            source: hash(&mut text.as_slice(), &mut io::sink()).map_err(failed)?,
            next,
            change,
            readers,
            rest: state,
            asks,
            unknown,
        })
    }

    /// Every picture, clip and page its asks show, with the ask's id: to say
    /// which files of the desk's it is.
    pub fn media_mut(&mut self) -> impl Iterator<Item = (&str, &mut Media)> {
        self.asks.iter_mut().flat_map(|ask| {
            let id = &*ask.id;
            (ask.came.rounds.iter_mut())
                .flat_map(|round| round.posted.all_media_mut())
                .map(move |media| (id, media))
        })
    }

    /// Takes the files that came with answers into `copies`, and says which
    /// are not there.
    fn attach(&mut self, copies: &Copies) -> Result<Vec<Lack>, Error> {
        let mut lacks = Vec::new();
        for ask in &mut self.asks {
            let past = ask.came.was.get("history").and_then(Value::as_array);
            let past = past.into_iter().flatten().map(|round| &round["answer"]);
            let now = ask.came.was.get("answer").unwrap_or(&Value::Null);
            for (answer, round) in past.chain([now]).zip(&mut ask.came.rounds) {
                for file in attached(answer) {
                    let text = |name: &str| file[name].as_str().unwrap_or_default();
                    let (id, path) = (text("id"), text("path"));
                    let name = file["name"].as_str().unwrap_or(id).to_owned();
                    // Beside the desk's file, wherever that has been moved to.
                    let beside = self.folder.join(ATTACHED).join(&ask.id).join(id);
                    let from = match beside.is_file() {
                        true => beside,
                        false => path.into(),
                    };
                    match File::open(from) {
                        Ok(mut from) => {
                            let mut coming = copies.receive(None)?;
                            let size = io::copy(&mut from, &mut coming).map_err(failed)?;
                            let hash = coming.finish()?;
                            let copied = Copied { name, hash, size };
                            ask.came.files.insert(id.to_owned(), copied.clone());
                            if let Some(answer) = &mut round.answer {
                                answer.attachments.push(copied);
                            }
                        }
                        Err(error) => lacks.push(Lack {
                            ask: ask.id.clone(),
                            name,
                            why: error.to_string(),
                        }),
                    }
                }
            }
        }
        Ok(lacks)
    }

    /// What its file says still waits to be passed on, in order.
    fn waiting(&self) -> Result<Vec<Waits<'_>>, Error> {
        let bad =
            |what: &Value| Error::new("bad_desk", format!("What waits does not read: {what}"));
        let list = |name: &str| self.rest.get(name).and_then(Value::as_array);
        let mut waiting = Vec::new();
        for event in list("outbox").into_iter().flatten() {
            let (id, change) = (event["id"].as_str())
                .and_then(|id| id.rsplit_once(':'))
                .and_then(|(id, change)| Some((id, change.parse().ok()?)))
                .ok_or_else(|| bad(event))?;
            let ask = self.asks.iter().find(|ask| ask.id == id);
            if ask.is_none_or(|ask| event["bead"] != *ask.bead) {
                return Err(bad(event));
            }
            waiting.push(Waits {
                ask: id,
                to: Target::Bead,
                change,
                text: event["text"].as_str().unwrap_or_default(),
                reopen: event["reopen"].as_bool().unwrap_or_default(),
            });
        }
        let mut seen = HashSet::new();
        for id in list("brain").into_iter().flatten() {
            let ask = self.asks.iter().find(|ask| *id == *ask.id);
            let ask = ask.ok_or_else(|| bad(id))?;
            // Its page is written once, however often it was asked for.
            if seen.insert(&ask.id) {
                waiting.push(Waits {
                    ask: &ask.id,
                    to: Target::Brain,
                    change: ask.change,
                    text: "",
                    reopen: false,
                });
            }
        }
        Ok(waiting)
    }
}

impl OldAsk {
    fn read(
        id: &str,
        ask: Value,
        user: &str,
        unknown: &mut BTreeMap<String, usize>,
    ) -> Result<OldAsk, String> {
        let Value::Object(was) = ask else {
            return Err("it is no ask".into());
        };
        let text = |name: &str| was.get(name).and_then(Value::as_str);
        if text("id") != Some(id) {
            return Err("it has another id".into());
        }
        let bead = text("bead").ok_or("it names no Bead")?.to_owned();
        let change = was.get("revision").and_then(Value::as_i64);
        let change = change.ok_or("it has no revision")?;

        let past = match was.get("history") {
            None => &[][..],
            Some(past) => past.as_array().ok_or("its history is no list")?,
        };
        let mut now = was.clone();
        now.remove("history");
        let now = Value::Object(now);
        let mut rounds: Vec<Round> = Vec::new();
        for old in past.iter().chain([&now]) {
            let round = round(old, user).map_err(|why| match &old["round"] {
                Value::Null => why,
                number => format!("round {number}: {why}"),
            })?;
            if rounds.last().is_some_and(|last| last.round >= round.round) {
                return Err(format!("round {} is not after the one before", round.round));
            }
            let read = serde_json::to_value(&round).map_err(|error| error.to_string())?;
            find_unknown(old, &read, "", unknown);
            for file in attached(&old["answer"]) {
                let id = file["id"].as_str().unwrap_or_default();
                if !is_name(id) {
                    return Err(format!("{id:?} is no file that came with an answer"));
                }
            }
            if old["bead"] != *bead {
                *unknown
                    .entry("another bead of an earlier round".into())
                    .or_default() += 1;
            }
            rounds.push(round);
        }
        Ok(OldAsk {
            id: id.to_owned(),
            bead,
            change,
            at: rounds
                .last()
                .map(|now| now.updated_at.clone())
                .unwrap_or_default(),
            came: Came {
                rounds,
                files: BTreeMap::new(),
                was,
            },
        })
    }
}

/// The files that came with an answer.
fn attached(answer: &Value) -> impl Iterator<Item = &Value> {
    answer["attachments"].as_array().into_iter().flatten()
}

/// Whether it names a file in a folder, and nothing outside it.
fn is_name(id: &str) -> bool {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    !id.is_empty() && !id.starts_with('.') && id.chars().all(is_plain)
}

/// Gives what `it` leaves out, or holds nothing for, its value of `empty`.
fn fill(it: &mut Value, empty: Value) {
    if let (Value::Object(it), Value::Object(empty)) = (it, empty) {
        for (name, empty) in empty {
            let held = it.entry(name).or_insert(Value::Null);
            if held.is_null() {
                *held = empty;
            }
        }
    }
}

fn each<'a>(it: &'a mut Value, list: &str) -> impl Iterator<Item = &'a mut Value> {
    (it.get_mut(list).and_then(Value::as_array_mut))
        .into_iter()
        .flatten()
}

/// One round as it was there, as this desk reads it. Its media and the files
/// with its answer are not yet the desk's.
fn round(old: &Value, user: &str) -> Result<Round, String> {
    let mut it = old.clone();
    let created = it["created_at"].clone();
    let title = it["title"].clone();
    fill(
        &mut it,
        json!({
            "round": 1, "kind": "look", "question": title, "recommend": "", "project": "",
            "asked_by": "", "media": [], "options": [], "marks": [], "comments": [],
            "updated_at": created,
        }),
    );
    for option in each(&mut it, "options") {
        fill(option, json!({"why": "", "media": []}));
    }
    for question in each(&mut it, "questions") {
        fill(
            question,
            json!({"question": "", "recommend": "", "media": [], "options": []}),
        );
        for option in each(question, "options") {
            fill(option, json!({"why": "", "media": []}));
        }
    }
    for reply in each(&mut it, "replies") {
        fill(reply, json!({"done": false}));
    }
    for comment in each(&mut it, "comments") {
        let is_user = comment["author"] == user;
        fill(comment, json!({"is_user": is_user}));
    }
    if let Some(answer) = it.get_mut("answer").filter(|answer| answer.is_object()) {
        fill(answer, json!({"by": user, "options": [], "comment": ""}));
        if let Some(answer) = answer.as_object_mut() {
            answer.remove("attachments");
        }
    }
    let mut round: Round = serde_json::from_value(it).map_err(|error| error.to_string())?;
    if round.posted.kind == "completion" && round.posted.notice.is_none() {
        return Err("it does not say how the work ended".into());
    }
    if let Some(check) = round.check.take_if(|check| check.running) {
        round.check = Some(JobCheck {
            at: check.at,
            ..stopped_check()
        });
    }
    Ok(round)
}

/// Counts what `old` holds and `read` does not, by where it is.
fn find_unknown(old: &Value, read: &Value, at: &str, unknown: &mut BTreeMap<String, usize>) {
    match (old, read) {
        (Value::Object(old), Value::Object(read)) => {
            for (name, old) in old {
                // Read another way, or the record's own.
                let is_known = match at {
                    "" => ["id", "bead", "revision"].contains(&name.as_str()),
                    "answer" => name == "attachments",
                    _ => false,
                };
                let is_empty = match old {
                    Value::Null | Value::Bool(false) => true,
                    Value::String(text) => text.is_empty(),
                    Value::Array(list) => list.is_empty(),
                    Value::Object(map) => map.is_empty(),
                    _ => false,
                };
                if is_known || is_empty {
                    continue;
                }
                let at = match at {
                    "" => name.clone(),
                    _ => format!("{at}.{name}"),
                };
                match read.get(name) {
                    Some(read) => find_unknown(old, read, &at, unknown),
                    None => *unknown.entry(at).or_default() += 1,
                }
            }
        }
        (Value::Array(old), Value::Array(read)) => {
            for (old, read) in old.iter().zip(read) {
                find_unknown(old, read, at, unknown);
            }
        }
        _ => {}
    }
}

impl Store {
    /// Whether `old` has been brought into `desk` already. Refused where
    /// that has asks of its own, or another desk's.
    pub fn has_imported(&self, desk: &str, old: &Old) -> Result<bool, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        has_imported(&self.db(), *desk_id, desk, old)
    }

    /// Brings `old` into `desk`, which has no asks yet, whole or not at all.
    /// What its pictures are has been said ([`Old::media_mut`]).
    pub fn import(&self, desk: &str, copies: &Copies, mut old: Old) -> Result<Imported, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        if has_imported(&self.db(), *desk_id, desk, &old)? {
            return Ok(Imported::default());
        }
        let lacks = old.attach(copies)?;
        let rest = content(&old.rest)?;
        let waiting = old.waiting()?;
        self.write(|tx| {
            has_imported(tx, *desk_id, desk, &old)?;
            tx.execute(
                "INSERT INTO imported (desk, source, next, change, rest) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![desk_id, old.source, old.next, old.change, rest],
            )
            .map_err(failed)?;
            let mut keys = BTreeMap::new();
            for ask in &old.asks {
                let number = crate::store::number(desk, &ask.id)?;
                tx.execute(
                    "INSERT INTO ask (desk, number, bead) VALUES (?1, ?2, ?3)",
                    params![desk_id, number, ask.bead],
                )
                .map_err(failed)?;
                let key = tx.last_insert_rowid();
                keys.insert(&*ask.id, key);
                let round = ask.came.rounds.last().map_or(1, |now| now.round);
                tx.execute(
                    "INSERT INTO record (desk, change, ask, round, kind, at, content) \
                     VALUES (?1, ?2, ?3, ?4, 'imported', ?5, ?6)",
                    params![desk_id, ask.change, key, round, ask.at, content(&ask.came)?],
                )
                .map_err(failed)?;
            }
            for (name, seen) in &old.readers {
                tx.execute(
                    "INSERT INTO reader (desk, name, seen) VALUES (?1, ?2, ?3)",
                    params![desk_id, name, seen],
                )
                .map_err(failed)?;
            }
            for it in &waiting {
                tx.execute(
                    "INSERT INTO delivery (ask, target, change, text, reopen) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![keys[it.ask], it.to.word(), it.change, it.text, it.reopen],
                )
                .map_err(failed)?;
            }
            Ok(())
        })?;
        Ok(Imported {
            asks: old.asks.len(),
            rounds: old.asks.iter().map(|ask| ask.came.rounds.len()).sum(),
            waiting: waiting.len(),
            unknown: old.unknown,
            lacks,
        })
    }

    /// Writes `desk` to `folder`, which is empty or not there, as the program
    /// before Ahjo Desk keeps one, with what still waits to be passed on. Says
    /// what of it that has no place for, or is not there: this desk still has
    /// it.
    pub fn export(&self, desk: &str, copies: &Copies, folder: &Path) -> Result<Vec<String>, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        let said = |error: io::Error| at(folder, error);
        fs::create_dir_all(folder).map_err(said)?;
        if fs::read_dir(folder).map_err(said)?.next().is_some() {
            let why = format!("{} is not empty: nothing is written over", folder.display());
            return Err(Error::new("not_empty", why));
        }
        // As the other program needs where its files are from anywhere.
        let folder = std::path::absolute(folder).map_err(said)?;
        let mut writing = Writing {
            copies,
            folder: &folder,
            left_out: Vec::new(),
        };
        let mut db = self.db();
        // One moment of the desk, read whole.
        let tx = db.transaction().map_err(failed)?;
        let mut asks: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
        {
            let mut found = tx
                .prepare(
                    "SELECT number, bead, change, round, kind, at, content FROM ask \
                     JOIN record ON record.ask = ask.id WHERE ask.desk = ?1 ORDER BY number, change",
                )
                .map_err(failed)?;
            let mut rows = found.query([desk_id]).map_err(failed)?;
            while let Some(row) = rows.next().map_err(failed)? {
                let number: i64 = row.get(0).map_err(failed)?;
                let id = format!("{}{number}", desk.prefix);
                let ask = asks.entry(id.clone()).or_default();
                let bead: String = row.get(1).map_err(failed)?;
                writing.add(&id, &bead, ask, &Record::read(row, 2)?)?;
            }
        }
        let state = state(&tx, *desk_id, desk, asks)?;
        drop(tx);
        if desk.not_for_chats {
            let left_out = "all of it was kept from chats, by this server's settings";
            writing.left_out.insert(0, left_out.into());
        }
        let mut text = serde_json::to_vec_pretty(&state).map_err(failed)?;
        text.push(b'\n');
        // Last: until it is there, so is no desk.
        written(&folder.join(STATE), &text).map_err(|error| at(&folder, error))?;
        Ok(writing.left_out)
    }
}

fn has_imported(db: &Connection, desk_id: i64, desk: &Desk, old: &Old) -> Result<bool, Error> {
    let before: Option<String> = db
        .query_row(
            "SELECT source FROM imported WHERE desk = ?1",
            [desk_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(failed)?;
    if before.as_deref() == Some(&*old.source) {
        return Ok(true);
    }
    let asks: i64 = db
        .query_row(
            "SELECT count(*) FROM ask WHERE desk = ?1",
            [desk_id],
            |row| row.get(0),
        )
        .map_err(failed)?;
    if before.is_some() || asks > 0 {
        let why = format!(
            "The desk {} holds {asks} asks, and not what {} holds now: nothing is added to them",
            desk.key,
            old.folder.display()
        );
        return Err(Error::new("desk_exists", why));
    }
    for ask in &old.asks {
        if crate::store::number(desk, &ask.id).is_err() {
            let why = format!(
                "{} is no ask of the desk {}, whose prefix is {}",
                ask.id, desk.key, desk.prefix
            );
            return Err(Error::new("bad_desk", why));
        }
    }
    Ok(false)
}

/// The whole file, around `asks`.
fn state(
    tx: &Transaction,
    desk_id: i64,
    desk: &Desk,
    asks: BTreeMap<String, Map<String, Value>>,
) -> Result<Map<String, Value>, Error> {
    let came: Option<(i64, String)> = tx
        .query_row(
            "SELECT change, rest FROM imported WHERE desk = ?1",
            [desk_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(failed)?;
    let (change, mut state) = match came {
        Some((change, rest)) => (change, serde_json::from_str(&rest).map_err(failed)?),
        None => (0, Map::new()),
    };
    let last: i64 = tx
        .query_row(
            "SELECT coalesce(max(change), 0) FROM record WHERE desk = ?1",
            [desk_id],
            |row| row.get(0),
        )
        .map_err(failed)?;

    let mut found = tx
        .prepare("SELECT name, seen FROM reader WHERE desk = ?1")
        .map_err(failed)?;
    let readers: BTreeMap<String, i64> = found
        .query_map([desk_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .and_then(Iterator::collect)
        .map_err(failed)?;

    let list = |state: &Map<String, Value>, name: &str| {
        let list = state.get(name).and_then(Value::as_array);
        list.cloned().unwrap_or_default()
    };
    let before = list(&state, "outbox");
    let mut found = tx
        .prepare(
            "SELECT number, bead, change, text, reopen, target FROM delivery \
             JOIN ask ON ask.id = delivery.ask WHERE desk = ?1 ORDER BY delivery.id",
        )
        .map_err(failed)?;
    let mut rows = found.query([desk_id]).map_err(failed)?;
    let (mut outbox, mut pages) = (Vec::new(), Vec::new());
    while let Some(row) = rows.next().map_err(failed)? {
        let mut read = || -> rusqlite::Result<()> {
            let id = format!("{}{}", desk.prefix, row.get::<_, i64>(0)?);
            if row.get::<_, String>(5)? == Target::Brain.word() {
                pages.push(json!(id));
                return Ok(());
            }
            let id = format!("{id}:{}", row.get::<_, i64>(2)?);
            outbox.push(match before.iter().find(|event| event["id"] == *id) {
                Some(event) => event.clone(),
                None => {
                    let text: String = row.get(3)?;
                    let text = Some(text).filter(|text| !text.is_empty());
                    let mut event =
                        json!({"id": id, "bead": row.get::<_, String>(1)?, "text": text});
                    if row.get(4)? {
                        event["reopen"] = json!(true);
                    }
                    event
                }
            });
            Ok(())
        };
        read().map_err(failed)?;
    }
    // As it was, less what has been written, and then what is new.
    let mut brain = list(&state, "brain");
    brain.retain(|id| pages.contains(id));
    pages.retain(|id| !brain.contains(id));
    brain.extend(pages);

    if state.contains_key("brain") || !brain.is_empty() {
        state.insert("brain".into(), json!(brain));
    }
    state.insert("next".into(), json!(next_number(tx, desk_id, desk)?));
    state.insert("sequence".into(), json!(last.max(change)));
    state.insert("cursors".into(), json!(readers));
    state.insert("outbox".into(), json!(outbox));
    state.insert("asks".into(), json!(asks));
    Ok(state)
}

struct Writing<'a> {
    copies: &'a Copies,
    folder: &'a Path,
    left_out: Vec<String>,
}

impl Writing<'_> {
    /// Adds a record to its ask, as the program before would have.
    fn add(
        &mut self,
        id: &str,
        bead: &str,
        ask: &mut Map<String, Value>,
        record: &Record,
    ) -> Result<(), Error> {
        let mut set = |name: &str, value: Value| ask.insert(name.into(), value);
        match record.kind.as_str() {
            "imported" => {
                let came: Came = record.content(id)?;
                for (name, file) in &came.files {
                    self.attach(id, name, file)?;
                }
                *ask = came.was;
                return Ok(());
            }
            "posted" => {
                let mut posted: Posted = record.content(id)?;
                if std::mem::take(&mut posted.not_for_chats) {
                    let round = record.round;
                    self.left_out
                        .push(format!("{id} round {round}: it was kept from chats"));
                }
                for media in posted.all_media_mut() {
                    self.place(id, media)?;
                }
                let mut before = std::mem::take(ask);
                let mut history = match before.remove("history") {
                    Some(Value::Array(history)) => history,
                    _ => Vec::new(),
                };
                if !before.is_empty() {
                    if before
                        .get("check")
                        .is_some_and(|check| check["running"] == true)
                    {
                        before.remove("check");
                    }
                    before.entry("round").or_insert(json!(1));
                    history.push(Value::Object(before));
                }
                if let Value::Object(posted) = json!(posted) {
                    *ask = posted;
                }
                let Value::Object(rest) = json!({
                    "id": id, "bead": bead, "round": record.round, "status": "open",
                    "answer": null, "marks": [], "comments": [], "created_at": record.at,
                    "history": history,
                }) else {
                    unreachable!("it is an object");
                };
                ask.extend(rest);
            }
            "answered" => {
                let given: Answer = record.content(id)?;
                let status = given.status();
                let mut answer = json!({
                    "verdict": given.verdict, "options": given.options,
                    "comment": given.comment, "at": record.at,
                });
                if given.verdict == ahjo_desk_model::Verdict::Grill {
                    answer["answers"] = json!(given.answers);
                }
                let mut files = Vec::new();
                for file in &given.attachments {
                    let name = format!("file-{}", &file.hash[..32]);
                    self.attach(id, &name, file)?;
                    let path = self.folder.join(ATTACHED).join(id).join(&name);
                    files.push(json!({"id": name, "path": path, "name": file.name}));
                }
                if !files.is_empty() {
                    answer["attachments"] = json!(files);
                }
                if let Some(via) = &given.via {
                    let round = record.round;
                    self.left_out
                        .push(format!("{id} round {round}: it was answered in {via}"));
                }
                set("status", json!(status));
                if let Some(before) = set("answer", answer).filter(|before| !before.is_null()) {
                    self.left_out.push(format!(
                        "{id} round {}: the answer of {}, which another took the place of",
                        record.round,
                        before["at"].as_str().unwrap_or("before")
                    ));
                }
            }
            "marked" => {
                set("marks", record.content(id)?);
            }
            "commented" => {
                let said: Comment = record.content(id)?;
                let mut comment =
                    json!({"author": said.author, "text": said.text, "at": record.at});
                if let Some(session) = said.session {
                    comment["session"] = json!(session);
                }
                if let Value::Array(comments) = ask.entry("comments").or_insert(json!([])) {
                    comments.push(comment);
                }
            }
            "taken" => {
                let Taken { session, tmux } = record.content(id)?;
                set("session", json!(session));
                match tmux {
                    Some(tmux) => set("tmux", json!(tmux)),
                    None => ask.remove("tmux"),
                };
            }
            "checking" => {
                set("check", json!({"running": true, "at": record.at}));
            }
            "checked" => {
                let found: JobCheck = record.content(id)?;
                let found = json!({
                    "ok": found.ok, "summary": found.summary, "lines": found.lines, "at": record.at,
                });
                set("check", found);
            }
            "dropped" => {
                let Dropped { comment, .. } = record.content(id)?;
                set("dropped", json!({"at": record.at, "comment": comment}));
                set("status", json!("dropped"));
            }
            // closed and withdrawn: the status they make.
            status => {
                set("status", json!(status));
            }
        }
        ask.insert("revision".into(), json!(record.change));
        ask.insert("updated_at".into(), json!(record.at));
        Ok(())
    }

    /// Puts the desk's copies of `media` in the folder, and names them: the
    /// file it was posted from may be another machine's.
    fn place(&mut self, id: &str, media: &mut Media) -> Result<(), Error> {
        media.unconverted = None;
        let files = std::mem::take(&mut media.files);
        let Some(first) = files.first() else {
            return Ok(());
        };
        let folder = self.folder.join("media").join(&first.hash);
        for file in &files {
            self.copy(id, file, &folder.join(&file.name))?;
        }
        let path = |path: &Path| path.to_string_lossy().into_owned();
        media.path = path(&folder.join(&first.name));
        media.root = media.root.take().map(|_| path(&folder));
        Ok(())
    }

    /// Puts a file that came with an answer where the other program looks.
    fn attach(&mut self, id: &str, name: &str, file: &Copied) -> Result<(), Error> {
        let folder = self.folder.join(ATTACHED).join(id);
        self.copy(id, file, &folder.join(name))?;
        if name.starts_with("file-") {
            let about = json!({"name": file.name}).to_string();
            let about = written(&folder.join(format!("{name}.json")), about.as_bytes());
            about.map_err(|error| at(&folder, error))?;
        }
        Ok(())
    }

    fn copy(&mut self, id: &str, file: &Copied, to: &Path) -> Result<(), Error> {
        let within = to.parent().unwrap_or(self.folder);
        fs::create_dir_all(within).map_err(|error| at(within, error))?;
        // One picture may be in many rounds.
        if to.exists() {
            return Ok(());
        }
        match self.copies.find(&file.hash) {
            Ok((_, mut from)) => File::create(to)
                .and_then(|mut to| {
                    io::copy(&mut from, &mut to)?;
                    to.sync_all()
                })
                .and_then(|()| synced(within))
                .map_err(|error| at(to, error)),
            Err(error) => {
                self.left_out
                    .push(format!("{id} {}: {}", file.name, error.message));
                Ok(())
            }
        }
    }
}

fn at(path: &Path, error: io::Error) -> Error {
    Error::new("store_failed", format!("{}: {error}", path.display()))
}
