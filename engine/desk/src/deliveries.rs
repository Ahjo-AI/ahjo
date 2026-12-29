//! What of an ask is to be passed on, until it has arrived: queued with the
//! record it comes from, so neither is there without the other, tried with
//! growing waits, then parked until somebody asks for it.

use ahjo_core::Error;
use ahjo_desk_model::{Ask, COMMAND_LINE, Status, Target, Undelivered, Verdict};
use rusqlite::{Connection, OptionalExtension, params};

use crate::store::{Desk, Store, failed, read};

/// How long to wait after each failure, in milliseconds. One more and it is
/// parked: after most of a working day.
const WAITS: [i64; 6] = [10_000, 60_000, 300_000, 1_800_000, 7_200_000, 21_600_000];

/// What `delivery.target` says of an answer whose session is still to be told
/// of it. A Desk app tells it, not the server: it waits for one to take it.
///
/// Its `due` says who may tell: 0, any app by itself, as the session has surely
/// not heard; a time to come, the app that holds it until then; one that is
/// past, nobody without the user's word. `asked` counts how often it was taken.
pub(crate) const SESSION: &str = "session";

/// How long an app that took a telling holds it, in milliseconds: longer than
/// the slowest thing it does with it, which is starting a session.
const HOLD: i64 = 180_000;

/// The `due` of a telling whose app does not know whether it arrived.
const UNSURE: i64 = 1;

/// What is known of a telling that a session still waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Telling {
    /// The session has not heard.
    Free,
    /// An app is telling it.
    Held,
    /// It may have heard: the app that told it is not sure, or never said.
    Unsure,
}

impl Telling {
    fn of(due: i64, now: i64) -> Self {
        match due {
            0 => Self::Free,
            due if due > now => Self::Held,
            _ => Self::Unsure,
        }
    }
}

/// An ask whose session is still to be told of its answer.
#[derive(Debug)]
pub struct Untold {
    pub ask: Ask,
    pub telling: Telling,
    /// Why the app that told it is not sure, when it said.
    pub why: String,
    /// What it was last taken with: the user's word to tell it again names it.
    pub claim: String,
}

/// What names the taking of the telling `row` that made it `asked` times.
fn claim(row: i64, asked: i64) -> String {
    format!("{row}.{asked}")
}

/// How a telling that an app took has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Told,
    /// Nothing of it reached the session.
    NotSent,
    Unsure,
}

/// One thing to pass on.
#[derive(Debug)]
pub struct Delivery {
    id: i64,
    asked: i64,
    /// The desk's key.
    pub desk: String,
    /// The ask, as it is now.
    pub ask: Ask,
    /// The change it comes from.
    pub change: i64,
    pub to: Target,
    /// What a Bead is told, as it was when it was recorded; nothing when
    /// only its labels may change.
    pub text: String,
    /// The Bead waited for what is now answered.
    pub reopen: bool,
}

/// Queues what the record `kind` of `ask`, its last one, sets in motion.
pub(crate) fn queue(
    db: &Connection,
    desk: &Desk,
    key: i64,
    ask: &Ask,
    kind: &str,
) -> Result<(), Error> {
    let is_answer = kind == "answered";
    if !is_answer && !matches!(kind, "posted" | "closed" | "withdrawn" | "dropped") {
        return Ok(());
    }
    if desk.tells_beads {
        let text = if is_answer { told(ask) } else { String::new() };
        let reopen = is_answer && ask.now.posted.folder.is_some();
        db.execute(
            "INSERT INTO delivery (ask, target, change, text, reopen) VALUES (?1, 'bead', ?2, ?3, ?4)",
            params![key, ask.revision, text, reopen],
        )
        .map_err(failed)?;
    }
    queue_telling_elsewhere(db, key, ask, is_answer)?;
    match is_answer && desk.tells_brain {
        true => queue_page(db, key, ask.revision),
        false => Ok(()),
    }
}

/// The session that asked is to be told of an answer given in a chat or on
/// the browser page. Of one that a Desk app sends, the app says whether it is
/// to be told, and of an ask that has moved on there is nothing left to tell.
fn queue_telling_elsewhere(
    db: &Connection,
    key: i64,
    ask: &Ask,
    is_answer: bool,
) -> Result<(), Error> {
    db.execute(
        "DELETE FROM delivery WHERE ask = ?1 AND target = ?2",
        params![key, SESSION],
    )
    .map_err(failed)?;
    let via = ask.now.answer.as_ref().and_then(|it| it.via.as_deref());
    let is_told_here = via.is_none_or(|via| via == COMMAND_LINE);
    match is_answer && !is_told_here {
        true => queue_telling(db, key, ask),
        false => Ok(()),
    }
}

/// A Desk app is to tell the session that asked of the answer, once.
pub(crate) fn queue_telling(db: &Connection, key: i64, ask: &Ask) -> Result<(), Error> {
    let session = ask.now.posted.session.as_deref().unwrap_or_default();
    if session.is_empty() || ask.now.status != Status::Answered {
        return Ok(());
    }
    db.execute(
        "INSERT INTO delivery (ask, target, change) VALUES (?1, ?2, ?3)",
        params![key, SESSION, ask.revision],
    )
    .map(drop)
    .map_err(failed)
}

/// The page is the whole ask as it is when it is written, so one is enough.
fn queue_page(db: &Connection, key: i64, change: i64) -> Result<(), Error> {
    db.execute(
        "DELETE FROM delivery WHERE ask = ?1 AND target = 'brain'",
        [key],
    )
    .and_then(|_| {
        db.execute(
            "INSERT INTO delivery (ask, target, change) VALUES (?1, 'brain', ?2)",
            [key, change],
        )
    })
    .map_err(failed)?;
    Ok(())
}

/// An answer as its Bead is told it.
fn told(ask: &Ask) -> String {
    let (Some(answer), Some(words)) = (&ask.now.answer, ask.now.answer_words()) else {
        return String::new();
    };
    let comment = match answer.comment.is_empty() {
        true => String::new(),
        false => format!(" — \"{}\"", answer.comment),
    };
    let files = match &ask.now.posted.folder {
        Some(folder) if answer.verdict == Verdict::Acknowledge => {
            format!("; the files are in {folder}/out")
        }
        _ => String::new(),
    };
    let id = &ask.id;
    format!(
        "{id} {}: {words}{comment}{files} (desk show {id})",
        answer.signed()
    )
}

impl Store {
    /// The first thing to pass on to `to` that is due at `now`, in
    /// milliseconds since 1970, of a desk and a Bead that `is_free` allows.
    pub fn due(
        &self,
        to: Target,
        now: i64,
        is_free: impl Fn(&str, &str) -> bool,
    ) -> Result<Option<Delivery>, Error> {
        let db = self.db();
        let mut found = db
            .prepare_cached(
                "SELECT delivery.id, change, text, reopen, desk, number, bead, asked FROM delivery \
                 JOIN ask ON ask.id = delivery.ask \
                 WHERE target = ?1 AND due <= ?2 ORDER BY delivery.id",
            )
            .map_err(failed)?;
        let mut rows = found.query(params![to.word(), now]).map_err(failed)?;
        while let Some(row) = rows.next().map_err(failed)? {
            let get = |at| row.get::<_, i64>(at).map_err(failed);
            // One of a desk that is not configured now waits for it.
            let Some((desk_id, desk)) = self.desk_of(get(4)?) else {
                continue;
            };
            if !is_free(&desk.key, &row.get::<_, String>(6).map_err(failed)?) {
                continue;
            }
            let id = format!("{}{}", desk.prefix, get(5)?);
            return Ok(Some(Delivery {
                id: get(0)?,
                asked: get(7)?,
                desk: desk.key.clone(),
                ask: read(&db, desk_id, desk, &id)?.1,
                change: get(1)?,
                to,
                text: row.get(2).map_err(failed)?,
                reopen: row.get(3).map_err(failed)?,
            }));
        }
        Ok(None)
    }

    /// When the next one to `to` that is not due at `now` will be.
    pub fn next_due(&self, to: Target, now: i64) -> Result<Option<i64>, Error> {
        self.db()
            .query_row(
                "SELECT min(due) FROM delivery WHERE target = ?1 AND due > ?2",
                params![to.word(), now],
                |row| row.get(0),
            )
            .map_err(failed)
    }

    /// It has arrived.
    pub fn delivered(&self, it: &Delivery) -> Result<(), Error> {
        self.write(|tx| {
            (tx.execute("DELETE FROM delivery WHERE id = ?1", [it.id]))
                .map(drop)
                .map_err(failed)
        })
    }

    /// Its Bead is open again. It is not reopened once more if the rest
    /// fails: somebody may have taken it up by then.
    pub fn reopened(&self, it: &Delivery) -> Result<(), Error> {
        self.db()
            .execute("UPDATE delivery SET reopen = 0 WHERE id = ?1", [it.id])
            .map(drop)
            .map_err(failed)
    }

    /// It has not arrived: it is due again after a while, or parked. When
    /// somebody asked for it since this try began, it is due at once.
    pub fn put_off(&self, it: &Delivery, now: i64, why: &str) -> Result<(), Error> {
        self.write(|tx| {
            let tries = tx
                .query_row(
                    "SELECT tries FROM delivery WHERE id = ?1 AND asked = ?2",
                    [it.id, it.asked],
                    |row| row.get::<_, u32>(0),
                )
                .optional()
                .map_err(failed)?;
            // Given up meanwhile, or asked for.
            let Some(tries) = tries else { return Ok(()) };
            let due = WAITS.get(tries as usize).map(|wait| now + wait);
            tx.execute(
                "UPDATE delivery SET why = ?2, due = ?3, tries = tries + 1 WHERE id = ?1",
                params![it.id, why, due],
            )
            .map(drop)
            .map_err(failed)
        })
    }

    /// What has not arrived of `desk`'s asks, or of every desk's, the oldest
    /// first. That of a desk no longer configured counts as parked.
    pub fn undelivered(&self, desk: Option<&str>) -> Result<Vec<Undelivered>, Error> {
        let db = self.db();
        let mut found = db
            .prepare_cached(
                "SELECT desk, key, prefix || number, bead, target, tries, due IS NULL, why \
                 FROM delivery JOIN ask ON ask.id = delivery.ask JOIN desk ON desk.id = ask.desk \
                 WHERE (?1 IS NULL OR key = ?1) AND target <> ?2 ORDER BY delivery.id",
            )
            .map_err(failed)?;
        let rows = found.query_map(params![desk, SESSION], |row| {
            let to: String = row.get(4)?;
            let mut it = Undelivered {
                desk: row.get(1)?,
                id: row.get(2)?,
                bead: row.get(3)?,
                to: match to == Target::Brain.word() {
                    true => Target::Brain,
                    false => Target::Bead,
                },
                tries: row.get(5)?,
                parked: row.get(6)?,
                why: row.get(7)?,
            };
            if self.desk_of(row.get(0)?).is_none() {
                it.parked = true;
                it.why = format!("the desk {} is not in the settings", it.desk);
            }
            Ok(it)
        });
        rows.and_then(Iterator::collect).map_err(failed)
    }

    /// The asks of `desk` whose session is still to be told of an answer, as of
    /// `now` in milliseconds since 1970, the oldest answer first.
    pub fn untold(&self, desk: &str, now: i64) -> Result<Vec<Untold>, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        let db = self.db();
        let mut found = db
            .prepare_cached(
                "SELECT number, due, why, delivery.id, asked FROM delivery JOIN ask ON ask.id = delivery.ask \
                 WHERE desk = ?1 AND target = ?2 ORDER BY delivery.id",
            )
            .map_err(failed)?;
        let rows = found.query_map(params![desk_id, SESSION], |row| {
            let claim = claim(row.get(3)?, row.get(4)?);
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, claim))
        });
        let kept: Vec<(i64, i64, String, String)> =
            rows.and_then(Iterator::collect).map_err(failed)?;
        let ask = |number: i64| read(&db, *desk_id, desk, &format!("{}{number}", desk.prefix));
        let untold = |(number, due, why, claim)| {
            Ok(Untold {
                ask: ask(number)?.1,
                telling: Telling::of(due, now),
                why,
                claim,
            })
        };
        kept.into_iter().map(untold).collect()
    }

    /// The ask `id` as it is now, when whoever asks is the one to tell its
    /// session of the answer to `round`, and the claim to end that with
    /// ([`Self::end_telling`]). Nobody else gets it for a while. One that the
    /// session may have heard is given only `again`: with the claim it had when
    /// the user said so, as his word counts for no later doubt.
    /// An answer may have been put in place of the one they had read.
    pub fn take_telling(
        &self,
        desk: &str,
        id: &str,
        round: i64,
        again: Option<&str>,
        now: i64,
    ) -> Result<Option<(Ask, String)>, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        self.write(|tx| {
            let (key, ask) = read(tx, *desk_id, desk, id)?;
            if ask.now.round != round {
                return Ok(None);
            }
            let kept: Option<(i64, i64, i64)> = tx
                .query_row(
                    "SELECT id, asked, due FROM delivery WHERE ask = ?1 AND target = ?2",
                    params![key, SESSION],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(failed)?;
            let may = |(row, asked, due): &(i64, i64, i64)| match Telling::of(*due, now) {
                Telling::Free => true,
                Telling::Held => false,
                Telling::Unsure => again == Some(claim(*row, *asked).as_str()),
            };
            let Some((row, ..)) = kept.filter(may) else {
                return Ok(None);
            };
            let asked: i64 = tx
                .query_row(
                    "UPDATE delivery SET due = ?2, asked = asked + 1, why = '' WHERE id = ?1 \
                     RETURNING asked",
                    [row, now + HOLD],
                    |row| row.get(0),
                )
                .map_err(failed)?;
            Ok(Some((ask, claim(row, asked))))
        })
    }

    /// Ends what was taken with `claim`; whether that still stood. One whose
    /// hold ran out does, until somebody takes the telling anew or another
    /// answer takes the place of the one it was for.
    pub fn end_telling(
        &self,
        desk: &str,
        id: &str,
        claim: &str,
        outcome: Outcome,
        why: &str,
    ) -> Result<bool, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        self.write(|tx| {
            let (key, _) = read(tx, *desk_id, desk, id)?;
            let its = "WHERE ask = ?1 AND target = ?2 AND due <> 0 AND id || '.' || asked = ?3";
            let done = match outcome {
                Outcome::Told => tx.execute(
                    &format!("DELETE FROM delivery {its}"),
                    params![key, SESSION, claim],
                ),
                Outcome::NotSent => tx.execute(
                    &format!("UPDATE delivery SET due = 0, why = '' {its}"),
                    params![key, SESSION, claim],
                ),
                Outcome::Unsure => tx.execute(
                    &format!("UPDATE delivery SET due = ?4, why = ?5 {its}"),
                    params![key, SESSION, claim, UNSURE, why],
                ),
            };
            Ok(done.map_err(failed)? > 0)
        })
    }

    /// Makes what has not arrived due now and tried as if anew: of these
    /// asks, or of all.
    pub fn retry(&self, desk: &str, ids: &[String]) -> Result<(), Error> {
        let again = "UPDATE delivery SET due = 0, tries = 0, asked = asked + 1";
        self.each(desk, ids, again).map(drop)
    }

    /// Passes on nothing more of what these asks have set in motion so far.
    pub fn give_up(&self, desk: &str, ids: &[String]) -> Result<usize, Error> {
        match ids.is_empty() {
            true => Ok(0),
            false => self.each(desk, ids, "DELETE FROM delivery"),
        }
    }

    fn each(&self, desk: &str, ids: &[String], change: &str) -> Result<usize, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        self.write(|tx| {
            if ids.is_empty() {
                let its = "WHERE ask IN (SELECT id FROM ask WHERE desk = ?1) AND target <> ?2";
                let its = format!("{change} {its}");
                return tx.execute(&its, params![desk_id, SESSION]).map_err(failed);
            }
            let mut count = 0;
            for id in ids {
                let (key, _) = read(tx, *desk_id, desk, id)?;
                let its = format!("{change} WHERE ask = ?1 AND target <> ?2");
                let done = tx.execute(&its, params![key, SESSION]);
                count += done.map_err(failed)?;
            }
            Ok(count)
        })
    }

    /// Queues the pages of these asks anew, or of all, where they have an
    /// answer; which those are.
    pub fn record_again(&self, desk: &str, ids: &[String]) -> Result<Vec<String>, Error> {
        let all: Vec<String>;
        let ids = match ids.is_empty() {
            true => {
                all = self.list(desk)?.0.into_iter().map(|ask| ask.id).collect();
                &all
            }
            false => ids,
        };
        let (desk_id, desk) = self.desk(desk)?;
        self.write(|tx| {
            let mut queued = Vec::new();
            for id in ids {
                let (key, ask) = read(tx, *desk_id, desk, id)?;
                if ask.rounds().any(|round| round.answer.is_some()) {
                    queue_page(tx, key, ask.revision)?;
                    queued.push(ask.id);
                }
            }
            Ok(queued)
        })
    }

    /// Whether the user still has an ask on this Bead to answer, on any desk.
    pub fn is_waited_for(&self, bead: &str) -> Result<bool, Error> {
        let db = self.db();
        let mut found = db
            .prepare_cached("SELECT desk, number FROM ask WHERE bead = ?1")
            .map_err(failed)?;
        let asks: Vec<(i64, i64)> = found
            .query_map([bead], |row| Ok((row.get(0)?, row.get(1)?)))
            .and_then(Iterator::collect)
            .map_err(failed)?;
        for (desk, number) in asks {
            let Some((desk_id, desk)) = self.desk_of(desk) else {
                continue;
            };
            let (_, ask) = read(&db, desk_id, desk, &format!("{}{number}", desk.prefix))?;
            if ask.now.status == Status::Open && !ask.now.posted.is_notice() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Something that is another after each answer, and after nothing else.
    pub fn last_answer(&self) -> Result<Option<String>, Error> {
        self.db()
            .query_row(
                "SELECT count(*), max(at) FROM record WHERE kind = 'answered'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map(|found: Option<(i64, Option<String>)>| {
                let (count, at) = found?;
                at.map(|at| format!("{at} {count}"))
            })
            .map_err(failed)
    }
}
