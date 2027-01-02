//! The answers the user has stored and not sent: no records, but the user's
//! own work, kept beside them (`stored.sql`). One becomes a record when it
//! is sent, by the way every answer goes ([`send`]). Until then only what
//! the user answers in is told of it, and `Store::change` does not move.

use std::collections::BTreeSet;

use ahjo_core::Error;
use ahjo_desk_model::{Answer, Ask, Copied, Mark, Stored, StoredRef, StoredRefused};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::deliveries::queue_line;
use crate::draft::bad;
use crate::feedback::{DraftAnswer, Seen, check_is_open};
use crate::store::{Desk, Store, content, failed, now, read, send};

/// What a stored answer holds.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Held {
    answer: Answer,
    marks: Vec<Mark>,
}

/// What became of stored answers that were to be sent. One in neither was
/// sent, or dropped, before.
#[derive(Debug, Default)]
pub struct SentStored {
    /// Each with its desk's key.
    pub sent: Vec<(String, Ask)>,
    pub refused: Vec<StoredRefused>,
}

/// Stored answers as one session is to be told them.
#[derive(Debug)]
pub struct Discussed {
    /// Each ask at the round that was answered, as if it had the answer.
    pub asks: Vec<Ask>,
    rows: Vec<Row>,
}

/// A row of a stored answer.
#[derive(Debug)]
struct Row {
    id: i64,
    ask: i64,
    round: i64,
    at: String,
    content: String,
}

impl Row {
    fn held(&self, id: &str) -> Result<Held, Error> {
        let mut held: Held = serde_json::from_str(&self.content)
            .map_err(|error| failed(format!("the stored answer to {id} does not read: {error}")))?;
        held.answer.at.clone_from(&self.at);
        Ok(held)
    }
}

impl Held {
    /// What sends it, given in `via`.
    fn draft(&self, via: Option<String>) -> DraftAnswer {
        let answer = self.answer.clone();
        DraftAnswer {
            by: answer.by,
            via,
            verdict: answer.verdict,
            options: answer.options,
            comment: answer.comment,
            answers: answer.answers,
            attachments: answer.attachments,
        }
    }
}

impl Store {
    /// Stores the user's answer to an open ask, with all the marks that go
    /// with it, in place of the one they were shown stored. Only one that
    /// could be sent is taken.
    pub fn store_answer(
        &self,
        desk: &str,
        id: &str,
        seen: Seen,
        draft: DraftAnswer,
        marks: Vec<Mark>,
    ) -> Result<Stored, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        let stored = self.write(|tx| {
            let (key, mut ask) = read(tx, *desk_id, desk, id)?;
            seen.check(&ask)?;
            check_is_open(&ask)?;
            if ask.now.posted.is_notice() {
                return Err(bad(
                    "A completion notice is closed or sent back at once, not stored",
                ));
            }
            let answer = draft.checked_with(&mut ask, Some(marks))?;
            let marks = std::mem::take(&mut ask.now.marks);
            let held = content(&Held { answer, marks })?;
            // Stored before, and only the word of it was lost.
            if let Some(row) = row_of(tx, key)?
                && (row.round, &row.content) == (ask.now.round, &held)
            {
                return shown(tx, *desk_id, desk, id, &row);
            }
            check_seen(tx, key, id, seen)?;
            tx.execute(
                "INSERT OR REPLACE INTO answer (ask, round, at, content) VALUES (?1, ?2, ?3, ?4)",
                params![key, ask.now.round, now(), held],
            )
            .map_err(failed)?;
            let row = row_of(tx, key)?.ok_or_else(|| failed("a stored answer is not there"))?;
            shown(tx, *desk_id, desk, id, &row)
        })?;
        self.stored_changed();
        Ok(stored)
    }

    /// The stored answers to a desk's asks, the first stored first, each with
    /// why it cannot be sent if it cannot.
    pub fn stored(&self, desk: &str) -> Result<Vec<Stored>, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        let db = self.db();
        let mut found = db
            .prepare_cached(
                "SELECT number, answer.id, ask, round, at, content FROM answer \
                 JOIN ask ON ask.id = answer.ask WHERE desk = ?1 ORDER BY answer.id",
            )
            .map_err(failed)?;
        let rows = found.query_map([desk_id], |row| {
            Ok((row.get::<_, i64>(0)?, as_row(row, 1)?))
        });
        let rows: Vec<(i64, Row)> = rows.and_then(Iterator::collect).map_err(failed)?;
        (rows.iter())
            .map(|(number, row)| {
                let id = format!("{}{number}", desk.prefix);
                shown(&db, *desk_id, desk, &id, row)
            })
            .collect()
    }

    /// Sends these stored answers, each to its own ask, as given in `via`.
    /// One that cannot be sent stays stored, and the others go. The sessions
    /// that asked are `to_tell`, as they always are with a `via`.
    pub fn send_stored(
        &self,
        asked: &[StoredRef],
        via: Option<&str>,
        to_tell: bool,
    ) -> Result<SentStored, Error> {
        let done = self.write(|tx| {
            let mut done = SentStored::default();
            let mut bundle = None;
            for it in once(asked) {
                let (desk_id, desk) = self.desk(&it.desk)?;
                let (key, ask) = read(tx, *desk_id, desk, &it.id)?;
                let Some(row) = row_of(tx, key)? else {
                    continue;
                };
                let mut refuse = |why: String| {
                    done.refused.push(StoredRefused {
                        desk: it.desk.clone(),
                        id: it.id.clone(),
                        why,
                    });
                };
                if row.id != it.change {
                    refuse(format!("{} was stored again since you saw it", it.id));
                    continue;
                }
                let held = row.held(&it.id)?;
                if let Some(why) = why_not(ask.clone(), &row, &held) {
                    refuse(why);
                    continue;
                }
                let draft = held.draft(via.map(str::to_owned));
                let ask = send(tx, *desk_id, desk, key, ask, draft, Some(held.marks))?;
                if to_tell && via.is_none() {
                    queue_line(tx, key, &ask)?;
                }
                let bundle = match bundle {
                    Some(bundle) => bundle,
                    None => *bundle.insert(new_bundle(tx, "send", "", None)?),
                };
                share(tx, bundle, &row)?;
                forget(tx, key)?;
                done.sent.push((it.desk.clone(), ask));
            }
            Ok(done)
        })?;
        if !done.sent.is_empty() {
            self.stored_changed();
        }
        Ok(done)
    }

    /// Drops these stored answers. One stored again since stays.
    pub fn drop_stored(&self, asked: &[StoredRef]) -> Result<(), Error> {
        self.write(|tx| {
            for it in once(asked) {
                let (desk_id, desk) = self.desk(&it.desk)?;
                let (key, _) = read(tx, *desk_id, desk, &it.id)?;
                if row_of(tx, key)?.is_some_and(|row| row.id == it.change) {
                    forget(tx, key)?;
                }
            }
            Ok(())
        })?;
        self.stored_changed();
        Ok(())
    }

    /// These stored answers, to discuss with one session.
    pub fn discussed(&self, asked: &[StoredRef]) -> Result<Discussed, Error> {
        if asked.is_empty() {
            return Err(bad("Choose at least one stored answer to discuss"));
        }
        let db = self.db();
        let (mut asks, mut rows) = (Vec::new(), Vec::new());
        for it in once(asked) {
            let (desk_id, desk) = self.desk(&it.desk)?;
            let (key, ask) = read(&db, *desk_id, desk, &it.id)?;
            let Some(row) = row_of(&db, key)? else {
                let why = format!("The answer to {} is no longer stored", it.id);
                return Err(changed(why));
            };
            if row.id != it.change {
                return Err(changed(format!(
                    "The answer to {} was stored again elsewhere since you saw it",
                    it.id
                )));
            }
            asks.extend(as_answered(ask, &row, row.held(&it.id)?));
            rows.push(row);
        }
        Ok(Discussed { asks, rows })
    }

    /// Keeps that `session` was told of them, with this `note`. They stay
    /// stored.
    pub fn discussed_with(&self, it: &Discussed, session: &str, note: &str) -> Result<(), Error> {
        self.write(|tx| {
            let bundle = new_bundle(tx, "discuss", note, Some(session))?;
            it.rows.iter().try_for_each(|row| share(tx, bundle, row))
        })
    }
}

/// Refuses what would take the place of a stored answer to the ask `id` that
/// whoever writes has not `seen`.
pub(crate) fn check_seen(tx: &Transaction, ask: i64, id: &str, seen: Seen) -> Result<(), Error> {
    match row_of(tx, ask)? {
        Some(row) if row.id != seen.stored => Err(changed(format!(
            "Another answer to {id} was stored elsewhere since"
        ))),
        _ => Ok(()),
    }
}

/// Drops the stored answer to an ask; whether there was one.
pub(crate) fn forget(tx: &Transaction, ask: i64) -> Result<bool, Error> {
    let gone = tx.execute("DELETE FROM answer WHERE ask = ?1", [ask]);
    Ok(gone.map_err(failed)? > 0)
}

/// The files that came with stored answers and with those that were shared,
/// each with its ask's id. A database of before there were any has none.
pub(crate) fn attached(db: &Connection) -> Result<Vec<(String, Copied)>, Error> {
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(failed)?;
    if version < 2 {
        return Ok(Vec::new());
    }
    let mut found = db
        .prepare(
            "SELECT prefix || number, held.content FROM \
             (SELECT ask, content FROM answer UNION ALL SELECT ask, content FROM bundle_round) \
             AS held JOIN ask ON ask.id = held.ask JOIN desk ON desk.id = ask.desk",
        )
        .map_err(failed)?;
    let rows = found.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
    let rows: Vec<(String, String)> = rows.and_then(Iterator::collect).map_err(failed)?;
    let mut files = Vec::new();
    for (id, held) in rows {
        let held: Held = serde_json::from_str(&held)
            .map_err(|error| failed(format!("a stored answer to {id} does not read: {error}")))?;
        let its = held.answer.attachments.into_iter();
        files.extend(its.map(|file| (id.clone(), file)));
    }
    Ok(files)
}

/// Each stored answer named once, however often it is.
fn once(asked: &[StoredRef]) -> impl Iterator<Item = &StoredRef> {
    let mut seen = BTreeSet::new();
    asked
        .iter()
        .filter(move |it| seen.insert((&it.desk, &it.id)))
}

fn changed(why: String) -> Error {
    Error::new("stored_changed", why)
}

/// The answer row that starts at column `first`.
fn as_row(row: &rusqlite::Row, first: usize) -> rusqlite::Result<Row> {
    Ok(Row {
        id: row.get(first)?,
        ask: row.get(first + 1)?,
        round: row.get(first + 2)?,
        at: row.get(first + 3)?,
        content: row.get(first + 4)?,
    })
}

fn row_of(db: &Connection, ask: i64) -> Result<Option<Row>, Error> {
    db.query_row(
        "SELECT id, ask, round, at, content FROM answer WHERE ask = ?1",
        [ask],
        |row| as_row(row, 0),
    )
    .optional()
    .map_err(failed)
}

fn shown(db: &Connection, desk_id: i64, desk: &Desk, id: &str, row: &Row) -> Result<Stored, Error> {
    let (_, ask) = read(db, desk_id, desk, id)?;
    let held = row.held(id)?;
    let refused = why_not(ask, row, &held);
    Ok(Stored {
        desk: desk.key.clone(),
        id: id.to_owned(),
        round: row.round,
        change: row.id,
        answer: held.answer,
        marks: held.marks,
        refused,
    })
}

/// Why `ask`, as it is now, does not take the answer stored in `row`.
fn why_not(mut ask: Ask, row: &Row, held: &Held) -> Option<String> {
    if let Err(error) = check_is_open(&ask) {
        return Some(error.message);
    }
    if ask.now.round != row.round {
        return Some(format!(
            "{} has a new round, {}: you answered round {}",
            ask.id, ask.now.round, row.round
        ));
    }
    let taken = (held.draft(None)).checked_with(&mut ask, Some(held.marks.clone()));
    taken.err().map(|error| error.message)
}

/// `ask` at the round in `row`, as it would read with what is held.
fn as_answered(mut ask: Ask, row: &Row, held: Held) -> Option<Ask> {
    while ask.now.round > row.round {
        ask.now = ask.history.pop()?;
    }
    ask.now.answer = Some(held.answer);
    ask.now.marks = held.marks;
    Some(ask)
}

fn new_bundle(
    tx: &Transaction,
    purpose: &str,
    note: &str,
    receiver: Option<&str>,
) -> Result<i64, Error> {
    let at = now();
    tx.execute(
        "INSERT INTO bundle (purpose, note, receiver, at, sent_at) VALUES (?1, ?2, ?3, ?4, ?4)",
        params![purpose, note, receiver, at],
    )
    .map_err(failed)?;
    Ok(tx.last_insert_rowid())
}

/// Puts a copy of a stored answer in a bundle.
fn share(tx: &Transaction, bundle: i64, row: &Row) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO bundle_round (bundle, ask, round, content) VALUES (?1, ?2, ?3, ?4)",
        params![bundle, row.ask, row.round, row.content],
    )
    .map(drop)
    .map_err(failed)
}
