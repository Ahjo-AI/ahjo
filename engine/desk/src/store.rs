//! The database: one file in the server's data folder, opened by that
//! server alone. A write is on the disk before it is answered.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use ahjo_core::Error;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use ahjo_desk_model::{
    Answer, Ask, AskFound, COMMAND_LINE, Comment, Copied, Draft, Dropped, JobCheck, Links, Mark,
    Posted, Round, Status, Tmux,
};

use crate::deliveries::{Retold, end_lines, queue, queue_line, queue_line_again};
use crate::draft::{Around, TEXT, bad, check_session, text};
use crate::feedback::{self, DraftAnswer, DraftComment, Seen, check_is_not_over, check_is_open};
use crate::stored;

/// The file in the data folder that holds the records.
pub(crate) const FILE: &str = "desk.sqlite";
/// What `PRAGMA user_version` says of a file this code reads.
pub(crate) const SCHEMA: i64 = 2;

/// One desk, as the server's config names it.
#[derive(Clone, Debug)]
pub struct Desk {
    /// What commands call it.
    pub key: String,
    /// What the user calls it.
    pub name: String,
    /// What its asks' numbers start with: letters, and its own for good.
    pub prefix: String,
    /// The number of its first ask.
    pub first: i64,
    /// Where its hands jobs are; a desk without takes none.
    pub jobs: Option<Jobs>,
    /// Its asks' Beads are told of them, and a brain of their answers.
    pub tells_beads: bool,
    pub tells_brain: bool,
}

/// The hands jobs of one desk.
#[derive(Clone, Debug, Default)]
pub struct Jobs {
    /// The folder every job's is in.
    pub work: PathBuf,
    /// What a folder's path is added to, to open it.
    pub files: Option<String>,
    /// The page the user works from.
    pub guide: Option<String>,
}

impl Jobs {
    fn links(&self, folder: &str) -> Links {
        let side = |side| {
            let path = in_url(&format!("{folder}/{side}"));
            (self.files.as_ref()).map(|files| format!("{files}{path}"))
        };
        Links {
            from: side("in"),
            to: side("out"),
            guide: self.guide.clone(),
        }
    }
}

/// `path` as part of an address.
fn in_url(path: &str) -> String {
    let one = |byte: u8| match byte {
        b'/' | b'-' | b'_' | b'.' | b'~' => char::from(byte).to_string(),
        _ if byte.is_ascii_alphanumeric() => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    };
    path.bytes().map(one).collect()
}

/// How an ask ends without an answer, or after one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Close,
    Withdraw,
    /// The user sets an open ask aside, and no session is told. Holds why,
    /// or nothing.
    Drop(String),
}

impl End {
    fn kind(&self) -> &'static str {
        match self {
            End::Close => "closed",
            End::Withdraw => "withdrawn",
            End::Drop(_) => "dropped",
        }
    }
}

/// The records of every desk of one server.
pub struct Store {
    db: Mutex<Connection>,
    desks: BTreeMap<String, (i64, Desk)>,
    changed: watch::Sender<()>,
    /// Counts the changes to stored answers. It starts at the time the
    /// records were opened, so it never goes back.
    pub(crate) stored: AtomicI64,
    opened: String,
}

impl Store {
    /// Opens the records in `folder`, made on first use, for these desks.
    pub fn open(folder: &Path, desks: Vec<Desk>) -> Result<Store, Error> {
        let path = folder.join(FILE);
        let mut db = Connection::open(&path).map_err(failed)?;
        // FULL: an answered write outlives a power cut, not only a crash.
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;",
        )
        .map_err(failed)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failed)?;
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(failed)?;
        match version {
            0..SCHEMA => {
                if version == 0 {
                    tx.execute_batch(include_str!("schema.sql"))
                        .map_err(failed)?;
                }
                // Version 1 held no stored answers.
                tx.execute_batch(include_str!("stored.sql"))
                    .map_err(failed)?;
                tx.pragma_update(None, "user_version", SCHEMA)
                    .map_err(failed)?;
            }
            SCHEMA => {}
            newer => {
                return Err(Error::new(
                    "newer_data",
                    format!(
                        "{} was written by a newer Ahjo Desk (its records are version {newer}, \
                         this one reads {SCHEMA}); update this one",
                        path.display()
                    ),
                ));
            }
        }
        let mut known = BTreeMap::new();
        for desk in desks {
            let id = enrolled(&tx, &desk)?;
            known.insert(desk.key.clone(), (id, desk));
        }
        end_checks(&tx)?;
        end_lines(&tx)?;
        tx.commit().map_err(failed)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_err(failed)?;
        Ok(Store {
            db: Mutex::new(db),
            desks: known,
            changed: watch::Sender::new(()),
            stored: AtomicI64::new(i64::try_from(now.as_millis()).unwrap_or_default()),
            opened: format!("{:x}", now.as_nanos()),
        })
    }

    /// Which opening of the records this is. Between two of them a backup may
    /// have taken their place, and count its changes from another past.
    pub fn opened(&self) -> &str {
        &self.opened
    }

    /// Told after each write, of any desk: whoever waits for one reads again.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Refuses what [`Store::post`] would.
    pub fn check(&self, desk: &str, draft: Draft, round_of: Option<&str>) -> Result<(), Error> {
        let (desk_id, desk) = self.desk(desk)?;
        drafted(&self.db(), *desk_id, desk, draft, round_of).map(drop)
    }

    /// Posts a new ask, or a new round of the ask `round_of`.
    pub fn post(&self, desk: &str, draft: Draft, round_of: Option<&str>) -> Result<Ask, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        self.write(|tx| {
            let Drafted {
                previous,
                bead,
                posted,
            } = drafted(tx, *desk_id, desk, draft, round_of)?;
            let (ask, id, round) = match previous {
                Some((key, ask)) => (key, ask.id, ask.now.round + 1),
                None => {
                    let number = next_number(tx, *desk_id, desk)?;
                    tx.execute(
                        "INSERT INTO ask (desk, number, bead) VALUES (?1, ?2, ?3)",
                        params![desk_id, number, bead],
                    )
                    .map_err(failed)?;
                    (
                        tx.last_insert_rowid(),
                        format!("{}{number}", desk.prefix),
                        1,
                    )
                }
            };
            record(tx, *desk_id, ask, round, "posted", &content(&posted)?)?;
            let (key, ask) = read(tx, *desk_id, desk, &id)?;
            queue(tx, desk, key, &ask, "posted")?;
            Ok(ask)
        })
    }

    /// Records the user's answer to an ask's current round, with `marks` in
    /// place of those there when it brings its own. One given before stays
    /// recorded, and this one stands. It takes the place of the stored one
    /// they were shown.
    pub fn answer(
        &self,
        desk: &str,
        id: &str,
        seen: Seen,
        draft: DraftAnswer,
        marks: Option<Vec<Mark>>,
    ) -> Result<Ask, Error> {
        self.answer_to_tell(desk, id, seen, draft, marks, false)
    }

    /// [`Self::answer`], and the session that asked is `to_tell` of it, as it
    /// always is with a `via`: neither is recorded without the other.
    pub fn answer_to_tell(
        &self,
        desk: &str,
        id: &str,
        seen: Seen,
        draft: DraftAnswer,
        marks: Option<Vec<Mark>>,
        to_tell: bool,
    ) -> Result<Ask, Error> {
        let to_tell = to_tell && draft.via.is_none();
        let (desk_id, desk) = self.desk(desk)?;
        // An answer that an agent records for the user is not what they
        // stored: that stays theirs to send or drop.
        let is_the_users = draft.via.as_deref() != Some(COMMAND_LINE);
        let (ask, was_stored) = self.write(|tx| {
            let (key, ask) = read(tx, *desk_id, desk, id)?;
            seen.check(&ask)?;
            let ask = send(tx, *desk_id, desk, key, ask, draft, marks)?;
            if to_tell {
                queue_line(tx, key, &ask)?;
            }
            if is_the_users {
                stored::check_seen(tx, key, id, seen)?;
            }
            let was_stored = is_the_users && stored::forget(tx, key)?;
            Ok((ask, was_stored))
        })?;
        if was_stored {
            self.stored_changed();
        }
        Ok(ask)
    }

    /// Records the user's answer that somebody else sends for the user: to
    /// an ask that is open, and never in place of an answer there is.
    pub fn answer_for_user(
        &self,
        desk: &str,
        id: &str,
        seen: Seen,
        draft: DraftAnswer,
    ) -> Result<Ask, Error> {
        self.add(desk, id, seen, "answered", |ask| {
            check_is_open(ask)?;
            content(&draft.checked(ask)?)
        })
    }

    /// Records the marks on an ask's current round, in place of those there.
    pub fn mark(&self, desk: &str, id: &str, seen: Seen, marks: Vec<Mark>) -> Result<Ask, Error> {
        self.add(desk, id, seen, "marked", |ask| {
            check_is_not_over(ask)?;
            content(&feedback::marks(marks, &ask.now)?)
        })
    }

    /// Adds what the user or an agent says under an ask's current round.
    pub fn comment(
        &self,
        desk: &str,
        id: &str,
        seen: Seen,
        draft: DraftComment,
    ) -> Result<Ask, Error> {
        self.add(desk, id, seen, "commented", |_| content(&draft.checked()?))
    }

    /// Ends an ask.
    pub fn end(&self, desk: &str, id: &str, seen: Seen, end: End) -> Result<Ask, Error> {
        self.add(desk, id, seen, end.kind(), |ask| {
            check_is_not_over(ask)?;
            if ask.now.posted.is_notice() && end != End::Withdraw {
                return Err(bad(
                    "Only the user closes a completion notice, with Close work; withdraw it when \
                     the work goes on",
                ));
            }
            let End::Drop(reason) = &end else {
                return Ok("{}".into());
            };
            if ask.now.status != Status::Open {
                let status = ask.now.status.word();
                return Err(bad(format!(
                    "Only an open ask can be dropped; {id} is {status}"
                )));
            }
            text(reason, "Drop comment", TEXT)?;
            content(&Dropped {
                at: String::new(),
                comment: reason.trim().to_owned(),
            })
        })
    }

    /// Records that the check of a hands job's current round has started: the
    /// user says it is done, with this `comment`.
    pub fn start_check(
        &self,
        desk: &str,
        id: &str,
        seen: Seen,
        comment: &str,
    ) -> Result<Ask, Error> {
        self.add(desk, id, seen, "checking", |ask| {
            if ask.now.posted.folder.is_none() {
                return Err(bad("Only a hands job has a check"));
            }
            if ask.now.status != Status::Open {
                return Err(bad(format!("{id} is {}", ask.now.status.word())));
            }
            if ask.now.check.as_ref().is_some_and(|check| check.running) {
                return Err(bad("The check is already running"));
            }
            text(comment, "Answer comment", TEXT)?;
            Ok("{}".into())
        })
    }

    /// Records what the check of round `round` found. A job that passes is
    /// answered with it, if nothing else has ended it meanwhile; one that
    /// does not stays open. `to_tell`: see [`Self::answer_to_tell`].
    pub fn finish_check(
        &self,
        desk: &str,
        id: &str,
        round: i64,
        found: JobCheck,
        done: DraftAnswer,
        to_tell: bool,
    ) -> Result<Ask, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        self.write(|tx| {
            let (key, ask) = read(tx, *desk_id, desk, id)?;
            // A round posted meanwhile is another job.
            if ask.now.round != round {
                return Ok(ask);
            }
            record(tx, *desk_id, key, round, "checked", &content(&found)?)?;
            if found.ok && ask.now.status == Status::Open {
                let to_tell = to_tell && done.via.is_none();
                let answer = done.of_a_job();
                record(tx, *desk_id, key, round, "answered", &content(&answer)?)?;
                let (_, ask) = read(tx, *desk_id, desk, id)?;
                queue(tx, desk, key, &ask, "answered")?;
                if to_tell {
                    queue_line(tx, key, &ask)?;
                }
            }
            Ok(read(tx, *desk_id, desk, id)?.1)
        })
    }

    /// Ties asks to another session, where their answers are then told: all
    /// of them, or none when one cannot be. Each with whether its answer is
    /// told there now.
    pub fn take(
        &self,
        desk: &str,
        ids: &[String],
        session: &str,
        tmux: Option<Tmux>,
    ) -> Result<Vec<(Ask, Retold)>, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        check_session(Some(session), tmux.as_ref())?;
        let taken = content(&Taken {
            session: session.to_owned(),
            tmux,
        })?;
        self.write(|tx| {
            let take = |id: &String| {
                let (key, ask) = read(tx, *desk_id, desk, id)?;
                check_is_not_over(&ask)?;
                record(tx, *desk_id, key, ask.now.round, "taken", &taken)?;
                let (_, ask) = read(tx, *desk_id, desk, id)?;
                let retold = queue_line_again(tx, key, &ask)?;
                Ok((ask, retold))
            };
            ids.iter().map(take).collect()
        })
    }

    /// Adds a record of this kind to an ask's current round, holding what
    /// `content` makes of the ask.
    fn add(
        &self,
        desk: &str,
        id: &str,
        seen: Seen,
        kind: &str,
        content: impl FnOnce(&Ask) -> Result<String, Error>,
    ) -> Result<Ask, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        self.write(|tx| {
            let (key, ask) = read(tx, *desk_id, desk, id)?;
            seen.check(&ask)?;
            record(tx, *desk_id, key, ask.now.round, kind, &content(&ask)?)?;
            let (_, ask) = read(tx, *desk_id, desk, id)?;
            queue(tx, desk, key, &ask, kind)?;
            Ok(ask)
        })
    }

    /// The asks that changed since `reader` last said what it had seen, the
    /// latest change last, and the change they are read up to.
    pub fn inbox(&self, desk: &str, reader: &str) -> Result<(Vec<Ask>, i64), Error> {
        let (desk_id, desk) = self.desk(desk)?;
        let db = self.db();
        let seen: i64 = db
            .query_row(
                "SELECT seen FROM reader WHERE desk = ?1 AND name = ?2",
                params![desk_id, reader],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?
            .unwrap_or(0);
        let mut asks = listed(&db, *desk_id, desk, Rounds::Current, 0)?;
        let upto = asks.iter().map(|ask| ask.revision).max().unwrap_or(0);
        asks.retain(|ask| ask.revision > seen);
        asks.sort_by_key(|ask| ask.revision);
        Ok((asks, upto))
    }

    /// Records that `reader` has seen every change up to `change`.
    pub fn seen(&self, desk: &str, reader: &str, change: i64) -> Result<(), Error> {
        let (desk_id, _) = self.desk(desk)?;
        // Never past the last one: what comes later would be missed. Never
        // back: two reads of one reader may end in either order.
        self.db()
            .execute(
                "INSERT INTO reader (desk, name, seen) VALUES (?1, ?2, \
                 min(?3, (SELECT coalesce(max(change), 0) FROM record WHERE desk = ?1))) \
                 ON CONFLICT (desk, name) DO UPDATE SET seen = max(seen, excluded.seen)",
                params![desk_id, reader, change],
            )
            .map_err(failed)?;
        Ok(())
    }

    pub fn ask(&self, desk: &str, id: &str) -> Result<Ask, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        Ok(read(&self.db(), *desk_id, desk, id)?.1)
    }

    /// Every ask of a desk by number, each at its current round: `history`
    /// is left empty. And the number of the last change they hold.
    pub fn list(&self, desk: &str) -> Result<(Vec<Ask>, i64), Error> {
        let (desk_id, desk) = self.desk(desk)?;
        let asks = listed(&self.db(), *desk_id, desk, Rounds::Current, 0)?;
        let change = asks.iter().map(|ask| ask.revision).max().unwrap_or(0);
        Ok((asks, change))
    }

    /// Every ask of a desk that changed after the change `after`, with every
    /// round, and the number of the desk's last change.
    pub fn since(&self, desk: &str, after: i64) -> Result<(Vec<Ask>, i64), Error> {
        let (desk_id, desk) = self.desk(desk)?;
        let db = self.db();
        let change = last_change(&db, *desk_id)?;
        let asks = listed(&db, *desk_id, desk, Rounds::All, after)?;
        Ok((asks, change))
    }

    /// The number of the last change to a desk's asks.
    pub fn change(&self, desk: &str) -> Result<i64, Error> {
        let (desk_id, _) = self.desk(desk)?;
        last_change(&self.db(), *desk_id)
    }

    /// The asks of a desk that hold every word of `query` in any round, with
    /// where.
    pub fn search(&self, desk: &str, query: &str) -> Result<Vec<AskFound>, Error> {
        let (desk_id, desk) = self.desk(desk)?;
        let asks = listed(&self.db(), *desk_id, desk, Rounds::All, 0)?;
        let found = asks.iter().filter_map(|ask| {
            let text = ask.found(query)?;
            Some(AskFound {
                ask: ask.line(),
                text,
            })
        });
        Ok(found.collect())
    }

    /// A number that is higher after each change to a stored answer, or to
    /// what is to be discussed, of any desk.
    pub fn stored_change(&self) -> i64 {
        self.stored.load(Ordering::SeqCst)
    }

    /// Tells whoever follows the stored answers of a change that is on the
    /// disk.
    pub(crate) fn stored_changed(&self) {
        self.stored.fetch_add(1, Ordering::SeqCst);
        self.changed.send_replace(());
    }

    /// The configured desk whose row is `id`.
    pub(crate) fn desk_of(&self, id: i64) -> Option<(i64, &Desk)> {
        (self.desks.values())
            .find(|(desk, _)| *desk == id)
            .map(|(desk, about)| (*desk, about))
    }

    pub(crate) fn desk(&self, key: &str) -> Result<&(i64, Desk), Error> {
        self.desks.get(key).ok_or_else(|| {
            let known: Vec<&str> = self.desks.keys().map(String::as_str).collect();
            Error::new(
                "unknown_desk",
                format!("Unknown desk {key}; known: {}", known.join(", ")),
            )
        })
    }

    pub(crate) fn db(&self) -> MutexGuard<'_, Connection> {
        // A panic while it was held rolled its transaction back.
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `change` whole or not at all, and tells of it once it is on the
    /// disk.
    pub(crate) fn write<T>(
        &self,
        change: impl FnOnce(&Transaction) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut db = self.db();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failed)?;
        let done = change(&tx)?;
        tx.commit().map_err(failed)?;
        drop(db);
        self.changed.send_replace(());
        Ok(done)
    }
}

/// What a draft makes.
struct Drafted {
    /// The ask it is a round of, with its row's key.
    previous: Option<(i64, Ask)>,
    bead: String,
    posted: Posted,
}

fn drafted(
    db: &Connection,
    desk_id: i64,
    desk: &Desk,
    draft: Draft,
    round_of: Option<&str>,
) -> Result<Drafted, Error> {
    let previous = match round_of {
        Some(id) => Some(read(db, desk_id, desk, id)?),
        None => None,
    };
    let before = previous.as_ref().map(|(_, ask)| ask);
    let bead = before.map(|ask| &ask.bead).or(draft.bead.as_ref());
    let is_notice = match &draft.kind {
        Some(kind) => kind == "completion",
        None => before.is_some_and(|ask| ask.now.posted.is_notice()),
    };
    let mut notices = Vec::new();
    if is_notice {
        notices = listed(db, desk_id, desk, Rounds::Current, 0)?;
        notices.retain(|ask| {
            ask.now.posted.is_notice()
                && Some(&ask.bead) == bead
                && Some(ask.id.as_str()) != round_of
        });
    }
    let around = Around {
        previous: before,
        notices: &notices,
        desk,
    };
    let (bead, posted) = around.checked(draft)?;
    Ok(Drafted {
        previous,
        bead,
        posted,
    })
}

/// The desk's row, made on first use. Its prefix is its asks' names, so it
/// never changes.
fn enrolled(tx: &Transaction, desk: &Desk) -> Result<i64, Error> {
    let found: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, prefix FROM desk WHERE key = ?1",
            [&desk.key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(failed)?;
    match found {
        Some((id, prefix)) if prefix == desk.prefix => Ok(id),
        Some((_, prefix)) => Err(Error::new(
            "bad_config",
            format!(
                "the asks of desk {} are numbered {prefix}1, {prefix}2, ...: its prefix stays {prefix}, not {}",
                desk.key, desk.prefix
            ),
        )),
        None => {
            let holder: Option<String> = tx
                .query_row(
                    "SELECT key FROM desk WHERE prefix = ?1",
                    [&desk.prefix],
                    |row| row.get(0),
                )
                .optional()
                .map_err(failed)?;
            if let Some(holder) = holder {
                return Err(Error::new(
                    "bad_config",
                    format!(
                        "desk {} cannot take the prefix {}: desk {holder} has it",
                        desk.key, desk.prefix
                    ),
                ));
            }
            tx.execute(
                "INSERT INTO desk (key, prefix) VALUES (?1, ?2)",
                params![desk.key, desk.prefix],
            )
            .map_err(failed)?;
            Ok(tx.last_insert_rowid())
        }
    }
}

/// Ends the checks that ran when the server last stopped, and with it.
fn end_checks(tx: &Transaction) -> Result<(), Error> {
    let mut found = tx
        .prepare(
            "SELECT desk, ask, round FROM record AS started WHERE kind = 'checking' AND NOT EXISTS \
             (SELECT 1 FROM record WHERE ask = started.ask AND change > started.change \
              AND kind IN ('checked', 'posted'))",
        )
        .map_err(failed)?;
    let running: Vec<(i64, i64, i64)> = found
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .and_then(Iterator::collect)
        .map_err(failed)?;
    let ended = content(&stopped_check())?;
    for (desk, ask, round) in running {
        record(tx, desk, ask, round, "checked", &ended)?;
    }
    Ok(())
}

/// What is said of a check that ran when the desk stopped.
fn stopped_check() -> JobCheck {
    JobCheck {
        summary: "The check did not finish: the desk stopped while it ran. Say Done again.".into(),
        ..JobCheck::default()
    }
}

/// The number of a desk's next ask.
fn next_number(db: &Connection, desk_id: i64, desk: &Desk) -> Result<i64, Error> {
    db.query_row(
        "SELECT max(coalesce(max(number) + 1, ?2), ?2, \
             coalesce((SELECT next FROM imported WHERE desk = ?1), ?2)) FROM ask WHERE desk = ?1",
        params![desk_id, desk.first],
        |row| row.get(0),
    )
    .map_err(failed)
}

/// Records the user's answer to the round `ask` is at, with `marks` in place
/// of those there when it brings its own, and queues who is to hear of it.
/// Every answer goes this way, stored first or not.
pub(crate) fn send(
    tx: &Transaction,
    desk_id: i64,
    desk: &Desk,
    key: i64,
    mut ask: Ask,
    draft: DraftAnswer,
    marks: Option<Vec<Mark>>,
) -> Result<Ask, Error> {
    let had = ask.now.marks.clone();
    let answer = draft.checked_with(&mut ask, marks)?;
    let round = ask.now.round;
    if ask.now.marks != had {
        record(tx, desk_id, key, round, "marked", &content(&ask.now.marks)?)?;
    }
    record(tx, desk_id, key, round, "answered", &content(&answer)?)?;
    let (_, ask) = read(tx, desk_id, desk, &ask.id)?;
    queue(tx, desk, key, &ask, "answered")?;
    Ok(ask)
}

/// Now, as records say it.
pub(crate) fn now() -> String {
    let now = jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S%.3f+00:00");
    now.to_string()
}

/// Adds one record, under the desk's next change number.
fn record(
    tx: &Transaction,
    desk: i64,
    ask: i64,
    round: i64,
    kind: &str,
    content: &str,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO record (desk, change, ask, round, kind, at, content) VALUES \
         (?1, (SELECT max(coalesce(max(change), 0), \
             coalesce((SELECT change FROM imported WHERE desk = ?1), 0)) + 1 \
             FROM record WHERE desk = ?1), ?2, ?3, ?4, ?5, ?6)",
        params![desk, ask, round, kind, now(), content],
    )
    .map_err(failed)?;
    Ok(())
}

enum Rounds {
    /// Each ask at its current round, its `history` left empty.
    Current,
    All,
}

fn last_change(db: &Connection, desk_id: i64) -> Result<i64, Error> {
    db.query_row(
        "SELECT coalesce(max(change), 0) FROM record WHERE desk = ?1",
        [desk_id],
        |row| row.get(0),
    )
    .map_err(failed)
}

/// Every ask of a desk that changed after the change `after`, by number.
fn listed(
    db: &Connection,
    desk_id: i64,
    desk: &Desk,
    rounds: Rounds,
    after: i64,
) -> Result<Vec<Ask>, Error> {
    let mut found = db
        .prepare_cached(
            "SELECT ask.number, ask.bead, record.change, record.round, record.kind, \
                    record.at, record.content \
             FROM ask JOIN record ON record.ask = ask.id \
             WHERE ask.desk = ?1 AND (?2 OR record.round = \
                 (SELECT max(round) FROM record AS newest WHERE newest.ask = ask.id)) \
                 AND (?3 = 0 OR ask.id IN \
                 (SELECT ask FROM record WHERE desk = ?1 AND change > ?3)) \
             ORDER BY ask.number, record.change",
        )
        .map_err(failed)?;
    let mut rows = found
        .query(params![desk_id, matches!(rounds, Rounds::All), after])
        .map_err(failed)?;
    let mut asks: Vec<Ask> = Vec::new();
    let mut reading: Option<(i64, Reading)> = None;
    while let Some(row) = rows.next().map_err(failed)? {
        let number: i64 = row.get(0).map_err(failed)?;
        if reading.as_ref().is_none_or(|(of, _)| *of != number) {
            let next = Reading::of(desk, number, row.get(1).map_err(failed)?);
            asks.extend(finished(reading.replace((number, next)))?);
        }
        if let Some((_, reading)) = &mut reading {
            reading.add(Record::read(row, 2)?)?;
        }
    }
    asks.extend(finished(reading)?);
    if matches!(rounds, Rounds::Current) {
        // An ask brought in came with its history.
        asks.iter_mut().for_each(|ask| ask.history.clear());
    }
    Ok(asks)
}

/// The ask `id` names, with its row's key.
pub(crate) fn read(
    db: &Connection,
    desk_id: i64,
    desk: &Desk,
    id: &str,
) -> Result<(i64, Ask), Error> {
    let number = number(desk, id)?;
    let (key, bead): (i64, String) = db
        .query_row(
            "SELECT id, bead FROM ask WHERE desk = ?1 AND number = ?2",
            params![desk_id, number],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(failed)?
        .ok_or_else(|| Error::new("unknown_ask", format!("Unknown ask: {id}")))?;
    let mut found = db
        .prepare_cached(
            "SELECT change, round, kind, at, content FROM record WHERE ask = ?1 ORDER BY change",
        )
        .map_err(failed)?;
    let mut rows = found.query([key]).map_err(failed)?;
    let mut reading = Reading::of(desk, number, bead);
    while let Some(row) = rows.next().map_err(failed)? {
        reading.add(Record::read(row, 0)?)?;
    }
    Ok((key, reading.finish()?))
}

/// The number in `id` when it is one of the desk's: its prefix, then a
/// number that does not start with 0.
fn number(desk: &Desk, id: &str) -> Result<i64, Error> {
    id.strip_prefix(&desk.prefix)
        .filter(|digits| !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .ok_or_else(|| Error::new("bad_id", "Invalid Q number"))
}

pub(crate) struct Record {
    pub change: i64,
    pub round: i64,
    pub kind: String,
    pub at: String,
    content: String,
}

impl Record {
    /// The record in `row`, from its column `first` on.
    pub fn read(row: &rusqlite::Row, first: usize) -> Result<Record, Error> {
        let read = || -> rusqlite::Result<Record> {
            Ok(Record {
                change: row.get(first)?,
                round: row.get(first + 1)?,
                kind: row.get(first + 2)?,
                at: row.get(first + 3)?,
                content: row.get(first + 4)?,
            })
        };
        read().map_err(failed)
    }

    /// What it holds, as a record of the ask `id`.
    pub fn content<T: DeserializeOwned>(&self, id: &str) -> Result<T, Error> {
        serde_json::from_str(&self.content).map_err(|error| self.unreadable(id, &error.to_string()))
    }

    fn unreadable(&self, id: &str, why: &str) -> Error {
        failed(format!(
            "change {} of {id} does not read: {why}",
            self.change
        ))
    }
}

/// What a record of another session taking an ask holds.
#[derive(Serialize, Deserialize)]
struct Taken {
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux: Option<Tmux>,
}

/// What a record of an ask holds that came from the program before Ahjo Desk,
/// which kept each desk in one file. Beside it is the ask as it was there,
/// whole, which nothing reads.
#[derive(Deserialize)]
pub(crate) struct Came {
    /// Oldest first.
    pub rounds: Vec<Round>,
    /// The files that came with its answers, by what each was called there.
    pub files: BTreeMap<String, Copied>,
}

/// An ask as its records are read, in order.
struct Reading {
    id: String,
    bead: String,
    rounds: Vec<Round>,
    revision: i64,
    jobs: Option<Jobs>,
}

impl Reading {
    fn of(desk: &Desk, number: i64, bead: String) -> Reading {
        Reading {
            jobs: desk.jobs.clone(),
            id: format!("{}{number}", desk.prefix),
            bead,
            rounds: Vec::new(),
            revision: 0,
        }
    }

    fn add(&mut self, record: Record) -> Result<(), Error> {
        self.revision = record.change;
        let at = record.at.clone();
        if record.kind == "imported" {
            let came: Came = record.content(&self.id)?;
            self.rounds = came.rounds;
            return Ok(());
        }
        if record.kind == "posted" {
            let posted: Posted = record.content(&self.id)?;
            // What its check would have said is no longer waited for.
            if let Some(before) = self.rounds.last_mut() {
                before.check = before.check.take().filter(|check| !check.running);
            }
            self.rounds.push(Round {
                round: record.round,
                status: Status::Open,
                posted,
                answer: None,
                marks: Vec::new(),
                comments: Vec::new(),
                dropped: None,
                check: None,
                created_at: at.clone(),
                updated_at: at,
            });
            return Ok(());
        }
        let status = match record.kind.as_str() {
            "commented" => {
                let said: Comment = record.content(&self.id)?;
                let at = at.clone();
                self.round(&record)?.comments.push(Comment { at, ..said });
                None
            }
            "marked" => {
                self.round(&record)?.marks = record.content(&self.id)?;
                None
            }
            "taken" => {
                let Taken { session, tmux } = record.content(&self.id)?;
                let posted = &mut self.round(&record)?.posted;
                (posted.session, posted.tmux) = (Some(session), tmux);
                None
            }
            "checking" => {
                let check = JobCheck {
                    running: true,
                    at: at.clone(),
                    ..JobCheck::default()
                };
                self.round(&record)?.check = Some(check);
                None
            }
            "checked" => {
                let found: JobCheck = record.content(&self.id)?;
                let at = at.clone();
                self.round(&record)?.check = Some(JobCheck { at, ..found });
                None
            }
            "answered" => {
                let given: Answer = record.content(&self.id)?;
                let status = given.status();
                let at = at.clone();
                self.round(&record)?.answer = Some(Answer { at, ..given });
                Some(status)
            }
            "dropped" => {
                let given: Dropped = record.content(&self.id)?;
                let at = at.clone();
                self.round(&record)?.dropped = Some(Dropped { at, ..given });
                Some(Status::Dropped)
            }
            "closed" => Some(Status::Closed),
            "withdrawn" => Some(Status::Withdrawn),
            kind => return Err(record.unreadable(&self.id, &format!("no record is a {kind}"))),
        };
        let round = self.round(&record)?;
        round.status = status.unwrap_or(round.status);
        round.updated_at = at;
        Ok(())
    }

    /// The round a record is about, which is the last one read.
    fn round(&mut self, record: &Record) -> Result<&mut Round, Error> {
        let is_there = (self.rounds.last()).is_some_and(|round| round.round == record.round);
        if !is_there {
            return Err(record.unreadable(&self.id, "its round is not there"));
        }
        Ok(self.rounds.last_mut().expect("it is there"))
    }

    fn finish(mut self) -> Result<Ask, Error> {
        let Some(now) = self.rounds.pop() else {
            return Err(failed(format!("{} has no round", self.id)));
        };
        let links = match (&self.jobs, &now.posted.folder) {
            (Some(jobs), Some(folder)) => Some(jobs.links(folder)),
            _ => None,
        };
        Ok(Ask {
            links,
            id: self.id,
            bead: self.bead,
            now,
            history: self.rounds,
            revision: self.revision,
        })
    }
}

fn finished(reading: Option<(i64, Reading)>) -> Result<Option<Ask>, Error> {
    reading.map(|(_, reading)| reading.finish()).transpose()
}

pub(crate) fn content(content: &impl serde::Serialize) -> Result<String, Error> {
    serde_json::to_string(content).map_err(failed)
}

pub(crate) fn failed(error: impl std::fmt::Display) -> Error {
    Error::new("store_failed", format!("The desk's records: {error}"))
}
