//! What of an ask is to be passed on, until it has arrived: queued with the
//! record it comes from, so neither is there without the other, tried with
//! growing waits, then parked until somebody asks for it.

use ahjo_core::Error;
use ahjo_desk_model::{Ask, COMMAND_LINE, Status, Target, Undelivered, Untold, Verdict, one_line};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::store::{Desk, Store, failed, read};

/// How long to wait after each failure, in milliseconds. One more and it is
/// parked: after most of a working day.
const WAITS: [i64; 6] = [10_000, 60_000, 300_000, 1_800_000, 7_200_000, 21_600_000];

/// What `delivery.target` says of the line that tells a session of the answer
/// to its ask. It is typed once: `due` is 0 until somebody begins to, and then
/// none. With a `why` it did not arrive, and waits for the user.
pub(crate) const LINE: &str = "line";

/// A line that is being typed, by whoever took it.
#[derive(Debug)]
pub struct Line {
    id: i64,
    pub session: String,
    /// When that session was created, when the ask says so.
    pub created: Option<i64>,
    /// The pane the agent worked in, by tmux's number, when the ask says so.
    pub pane: Option<u32>,
    pub text: String,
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
    queue_line_elsewhere(db, key, ask, is_answer)?;
    match is_answer && desk.tells_brain {
        true => queue_page(db, key, ask.revision),
        false => Ok(()),
    }
}

/// The session that asked is to be told of an answer given in a chat or on
/// the browser page. Of one that a Desk app sends, the app says whether it is
/// to be told, and of an ask that has moved on there is nothing left to tell.
fn queue_line_elsewhere(
    db: &Connection,
    key: i64,
    ask: &Ask,
    is_answer: bool,
) -> Result<(), Error> {
    db.execute(
        "DELETE FROM delivery WHERE ask = ?1 AND target = ?2",
        params![key, LINE],
    )
    .map_err(failed)?;
    let via = ask.now.answer.as_ref().and_then(|it| it.via.as_deref());
    let is_told_here = via.is_none_or(|via| via == COMMAND_LINE);
    match is_answer && !is_told_here {
        true => queue_line(db, key, ask),
        false => Ok(()),
    }
}

/// The session that asked is to be told of the answer.
pub(crate) fn queue_line(db: &Connection, key: i64, ask: &Ask) -> Result<(), Error> {
    let session = ask.now.posted.session.as_deref().unwrap_or_default();
    if session.is_empty() || ask.now.status != Status::Answered {
        return Ok(());
    }
    db.execute(
        "INSERT INTO delivery (ask, target, change, text) VALUES (?1, ?2, ?3, ?4)",
        params![key, LINE, ask.revision, line(ask)],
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

/// An answer as its session is told it, so that it reads as coming from the
/// Desk and a line break submits no part of it.
fn line(ask: &Ask) -> String {
    format!("[from Ahjo Desk] {}", one_line(&told(ask)))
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

/// Takes the line in `row` on for whoever is to type it, and nobody else.
fn begun(tx: &Transaction, row: i64, ask: &Ask, text: String) -> Result<Line, Error> {
    let begins = "UPDATE delivery SET due = NULL, why = '' WHERE id = ?1";
    tx.execute(begins, [row]).map_err(failed)?;
    let posted = &ask.now.posted;
    let tmux = posted.tmux.as_ref();
    let session = tmux.map(|it| &it.id).or(posted.session.as_ref());
    Ok(Line {
        id: row,
        session: session.cloned().unwrap_or_default(),
        created: tmux.map(|it| it.created),
        pane: tmux.and_then(|it| it.pane.strip_prefix('%')?.parse().ok()),
        text: match text.is_empty() {
            true => line(ask),
            false => text,
        },
    })
}

/// What a session that takes an ask over hears of its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retold {
    /// Nothing: there is none, or it arrived in the other session.
    No,
    Yes,
    /// The same as the other session may hear, where somebody has begun to
    /// type it.
    Both,
}

/// Queues the line of `ask` anew for the session that took the ask over, when
/// it is not known to have arrived. One begun in the other session is not
/// stopped once it is being typed, only no longer recorded.
pub(crate) fn queue_line_again(tx: &Transaction, key: i64, ask: &Ask) -> Result<Retold, Error> {
    let its =
        "DELETE FROM delivery WHERE ask = ?1 AND target = ?2 RETURNING due IS NULL AND why = ''";
    let begun = tx
        .query_row(its, params![key, LINE], |row| row.get::<_, bool>(0))
        .optional()
        .map_err(failed)?;
    if begun.is_some() {
        queue_line(tx, key, ask)?;
    }
    Ok(match begun {
        None => Retold::No,
        Some(false) => Retold::Yes,
        Some(true) => Retold::Both,
    })
}

/// Settles the lines of before this start. One that was being typed may have
/// arrived: only the user has it typed again. So has what a Desk app was to
/// tell before the server did: its row (`session`, `due` 0 until an app took
/// it) went when the session had heard. It has no text: [`begun`] makes it.
pub(crate) fn end_lines(tx: &Transaction) -> Result<(), Error> {
    for (which, why) in [
        (
            "target = 'line' AND due IS NULL AND why = ''",
            "the Desk stopped as it told it, so it may have been told",
        ),
        (
            "target = 'session' AND due = 0",
            "no Desk app had told it when the Desk was updated",
        ),
        (
            "target = 'session'",
            "the Desk was updated before it was sure, so it may have been told",
        ),
    ] {
        let ends =
            format!("UPDATE delivery SET target = 'line', due = NULL, why = ?1 WHERE {which}");
        tx.execute(&ends, [why]).map_err(failed)?;
    }
    Ok(())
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
        let rows = found.query_map(params![desk, LINE], |row| {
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

    /// The first line that nobody has begun to type, for whoever asks to type.
    pub fn next_line(&self) -> Result<Option<Line>, Error> {
        self.write(|tx| {
            let mut found = tx
                .prepare_cached(
                    "SELECT delivery.id, desk, number, text FROM delivery \
                     JOIN ask ON ask.id = delivery.ask \
                     WHERE target = ?1 AND due = 0 ORDER BY delivery.id",
                )
                .map_err(failed)?;
            let mut rows = found.query([LINE]).map_err(failed)?;
            while let Some(row) = rows.next().map_err(failed)? {
                let get = |at| row.get::<_, i64>(at).map_err(failed);
                // One of a desk that is not configured now waits for it.
                let Some((desk_id, desk)) = self.desk_of(get(1)?) else {
                    continue;
                };
                let (_, ask) = read(tx, desk_id, desk, &format!("{}{}", desk.prefix, get(2)?))?;
                let text = row.get(3).map_err(failed)?;
                return begun(tx, get(0)?, &ask, text).map(Some);
            }
            Ok(None)
        })
    }

    /// The line of the ask `id` that did not arrive, for the user to have
    /// typed in a session of their choice.
    pub fn untold_line(&self, desk: &str, id: &str) -> Result<Line, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        self.write(|tx| {
            let (key, ask) = read(tx, *desk_id, desk, id)?;
            let found = tx
                .query_row(
                    "SELECT id, text FROM delivery WHERE ask = ?1 AND target = ?2 AND why <> ''",
                    params![key, LINE],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(failed)?;
            let none = || Error::new("not_untold", format!("No session waits to be told of {id}"));
            let (row, text) = found.ok_or_else(none)?;
            begun(tx, row, &ask, text)
        })
    }

    /// Whether `line` is still to be typed: its ask may have been answered
    /// anew, taken over or ended since it was begun.
    pub fn stands(&self, line: &Line) -> Result<bool, Error> {
        let its = "SELECT EXISTS (SELECT 1 FROM delivery WHERE id = ?1)";
        (self.db().query_row(its, [line.id], |row| row.get(0))).map_err(failed)
    }

    /// The user needs nobody told what did not arrive as `line` of the ask
    /// `id`. Where that no longer waits nothing changes.
    pub fn drop_untold(&self, desk: &str, id: &str, line: i64) -> Result<(), Error> {
        let (desk_id, desk) = self.desk(desk)?;
        self.write(|tx| {
            let (key, _) = read(tx, *desk_id, desk, id)?;
            let its =
                "DELETE FROM delivery WHERE id = ?1 AND ask = ?2 AND target = ?3 AND why <> ''";
            (tx.execute(its, params![line, key, LINE]).map(drop)).map_err(failed)
        })?;
        self.stored_changed();
        Ok(())
    }

    /// The line has been typed, or has not for this `why`.
    pub fn typed(&self, line: &Line, typed: &Result<(), String>) -> Result<(), Error> {
        self.write(|tx| {
            match typed {
                Ok(()) => tx.execute("DELETE FROM delivery WHERE id = ?1", [line.id]),
                Err(why) => tx.execute(
                    "UPDATE delivery SET why = ?2 WHERE id = ?1",
                    params![line.id, why],
                ),
            }
            .map(drop)
            .map_err(failed)
        })?;
        // No record of the ask: what the user answers in hears of it so.
        self.stored_changed();
        Ok(())
    }

    /// The answers of `desk` whose session was not told, the oldest first.
    pub fn untold(&self, desk: &str) -> Result<Vec<Untold>, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        let db = self.db();
        let mut found = db
            .prepare_cached(
                "SELECT number, why, delivery.id FROM delivery JOIN ask ON ask.id = delivery.ask \
                 WHERE desk = ?1 AND target = ?2 AND why <> '' ORDER BY delivery.id",
            )
            .map_err(failed)?;
        let rows = found.query_map(params![desk_id, LINE], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        });
        let kept: Vec<(i64, String, i64)> = rows.and_then(Iterator::collect).map_err(failed)?;
        let untold = |(number, why, line)| {
            let (_, ask) = read(&db, *desk_id, desk, &format!("{}{number}", desk.prefix))?;
            Ok(Untold {
                id: ask.id,
                line,
                round: ask.now.round,
                session: ask.now.posted.session.unwrap_or_default(),
                why,
            })
        };
        kept.into_iter().map(untold).collect()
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
                return tx.execute(&its, params![desk_id, LINE]).map_err(failed);
            }
            let mut count = 0;
            for id in ids {
                let (key, _) = read(tx, *desk_id, desk, id)?;
                let its = format!("{change} WHERE ask = ?1 AND target <> ?2");
                let done = tx.execute(&its, params![key, LINE]);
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
