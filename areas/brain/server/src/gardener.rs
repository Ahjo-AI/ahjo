//! The gardener: what the brain's pages need each day without anybody asking.
//! Its own jobs take no judgement; what does is for the user's coding agent, as
//! the brain's instructions say ([`crate::tender`]).
//! It is off until the instance's file says at what time. How each of its jobs
//! last ended is in `tending.json` beside the index, written before the job
//! begins too, so that one that was cut off is known.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};
use std::time::Duration;

use ahjo_brain_contract::pages::{LeftPage, TendedPage, Tending, TendingJob, TendingShown};
use ahjo_brain_engine::{Brain, Instruction, Moved, Standing, Tended, Way, one_line};
use ahjo_core::Error;
use jiff::civil::{Date, Time};
use jiff::{Timestamp, ToSpan, Unit, Zoned};
use serde::{Deserialize, Serialize};

use crate::tender::Tender;

const EXPIRY: &str = "expiry";
const SOURCES: &str = "sources";
const JOBS: &[(&str, &str)] = &[
    (EXPIRY, "moves what no longer holds to the archive"),
    (SOURCES, "files the inbox's stored sources"),
];

/// What failed when the instructions themselves could not be read.
const INSTRUCTIONS: &str = "instructions";
/// How many pages an instruction's agent is given at a time.
const PAGES: usize = 500;

/// A clock may be set, and a machine sleeps: the time is looked at again.
const LOOK: Duration = Duration::from_secs(600);

#[derive(Default, Deserialize, Serialize)]
struct Known {
    /// When a server first knew that it is on: what was due before is not
    /// made up for.
    since: Option<Timestamp>,
    /// When it last began a day's work, all jobs of it.
    worked: Option<Timestamp>,
    #[serde(default)]
    last: BTreeMap<String, Tending>,
    /// How far each instruction is, by name.
    #[serde(default)]
    followed: BTreeMap<String, Followed>,
    /// Why the file does not have this.
    #[serde(skip)]
    unkept: Option<String>,
}

/// When an instruction was last followed to its end.
#[derive(Clone, Default, Deserialize, Serialize)]
struct Followed {
    /// That day, or the one before it was first seen.
    day: Date,
    /// The last commit when that began: what comes after it is new.
    commit: Option<String>,
    /// The commit it made then, which is not.
    own: Option<String>,
    /// Pages that it is still to be given, whether they changed or not.
    #[serde(default)]
    unread: Vec<String>,
    /// Those of them that are given a second time, only because a change to
    /// some other page could not be made.
    #[serde(default)]
    again: Vec<String>,
    /// When it is being followed again. Still here after that when the server
    /// stopped meanwhile, or something failed.
    #[serde(default)]
    begun: Option<Begun>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Begun {
    day: Date,
    commit: String,
    unread: Vec<String>,
}

pub struct Gardener {
    pub brain: Arc<Brain>,
    tender: Tender,
    /// When it works each day, by this machine's time. None when it is off.
    at: Option<Time>,
    file: PathBuf,
    known: Mutex<Known>,
    /// Held while it works: it does so once at a time.
    working: Mutex<()>,
    stops: AtomicBool,
}

impl Gardener {
    pub fn open(brain: Arc<Brain>, tender: Tender, at: Option<Time>, file: PathBuf) -> Gardener {
        let mut known = match std::fs::read(&file) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or_else(|error| {
                eprintln!("brain: {}: {error}", file.display());
                Known::default()
            }),
            Err(_) => Known::default(),
        };
        let was_on = known.since.is_some();
        known.since = at.and(known.since.or_else(|| Some(Timestamp::now())));
        for last in known.last.values_mut() {
            if last.ended.is_none() {
                last.fault = Some("the server stopped before it ended".into());
            }
        }
        let gardener = Gardener {
            brain,
            tender,
            at,
            file,
            known: Mutex::new(known),
            working: Mutex::default(),
            stops: AtomicBool::new(false),
        };
        let begun: Vec<String> = gardener.known().followed.keys().cloned().collect();
        for name in begun {
            gardener.catch_up(&name);
        }
        // Also that it is off, so that turned on again it makes up for nothing.
        if at.is_some() || was_on {
            gardener.note(|_| {});
        }
        gardener
    }

    /// Ends what it does after the page it is at, and waits for that.
    pub async fn stop(self: Arc<Self>) {
        self.stops.store(true, Ordering::Relaxed);
        let ended = tokio::task::spawn_blocking(move || {
            drop(self.working.lock().unwrap_or_else(PoisonError::into_inner));
        });
        let _ = ended.await;
    }

    /// Works each day at its time; at once when that passed with no server.
    pub async fn keep_tending(self: Arc<Self>) {
        let Some(at) = self.at else { return };
        loop {
            let now = Zoned::now();
            match due(&now, at, self.last_worked()) {
                None => {
                    let gardener = self.clone();
                    let done =
                        tokio::task::spawn_blocking(move || gardener.work(None, false, true));
                    let why = match done.await {
                        Ok(Ok(_)) => continue,
                        Ok(Err(error)) => error.message,
                        Err(error) => error.to_string(),
                    };
                    eprintln!("brain: tending: {why}");
                    tokio::time::sleep(LOOK).await;
                }
                Some(wait) => tokio::time::sleep(wait.min(LOOK)).await,
            }
        }
    }

    fn last_worked(&self) -> Option<Timestamp> {
        let (known, now) = (self.known(), Timestamp::now());
        let past = |time: &Timestamp| *time <= now;
        (known.worked.filter(past)).max(known.since.filter(past))
    }

    fn known(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes what is known, here and in its file. It holds here also when
    /// it cannot be written, which [`Gardener::fault`] says.
    fn note(&self, change: impl FnOnce(&mut Known)) {
        let mut known = self.known();
        change(&mut known);
        let kept = ahjo_brain_engine::replace(&self.file, &*known);
        known.unkept = (kept.err()).map(|error| format!("{}: {error}", self.file.display()));
    }

    /// Does every job, or the one called `only`, each to its own end. When it
    /// `is_trial` it says what it would do, and does and notes nothing.
    pub fn tend(&self, only: Option<&str>, is_trial: bool) -> Result<TendingShown, Error> {
        self.work(only, is_trial, false)
    }

    /// [`Gardener::tend`], or a day's work when it `is_due`.
    fn work(
        &self,
        only: Option<&str>,
        is_trial: bool,
        is_due: bool,
    ) -> Result<TendingShown, Error> {
        let is_own = |name: &str| JOBS.iter().any(|(job, _)| *job == name);
        if let Some(only) = only
            && !is_own(only)
        {
            let standing = self.brain.instructions()?;
            let names: Vec<&str> = (JOBS.iter().map(|(name, _)| *name))
                .chain(standing.all.iter().map(|known| known.name.as_str()))
                .chain(standing.faulty.iter().map(|(name, _)| name.as_str()))
                .collect();
            if !names.contains(&only) {
                let message = format!("there is no job {only}; the jobs are {}", names.join(", "));
                return Err(Error::new("bad_request", message));
            }
        }
        let _working = match self.working.try_lock() {
            Ok(working) => working,
            Err(TryLockError::Poisoned(working)) => working.into_inner(),
            Err(TryLockError::WouldBlock) => {
                let message = "the gardener is working now; brain tend shows how it ends";
                return Err(Error::new("tending", message));
            }
        };
        if is_due {
            self.note(|known| known.worked = Some(Timestamp::now()));
        }
        let mut jobs = Vec::new();
        for (name, does) in JOBS {
            if only.is_some_and(|only| only != *name) {
                continue;
            }
            let last = self.runs(name, is_trial, |tended| match *name {
                EXPIRY => self.brain.archive_expired(self.way(is_trial), tended),
                _ => self.brain.file_sources(self.way(is_trial), tended),
            });
            jobs.push(TendingJob {
                idle: self.idle(name),
                ..job(name, *does, Some(last))
            });
        }
        if !only.is_some_and(is_own) {
            self.follow_all(only, is_trial, is_due, &mut jobs);
        }
        Ok(TendingShown {
            at: self.time(),
            jobs,
        })
    }

    /// Has the agent follow each instruction that is due, or `only` the one.
    fn follow_all(
        &self,
        only: Option<&str>,
        is_trial: bool,
        is_due: bool,
        jobs: &mut Vec<TendingJob>,
    ) {
        let Standing { all, faulty } = match self.brain.instructions() {
            Ok(standing) => standing,
            Err(error) => {
                let last = self.runs(INSTRUCTIONS, is_trial, |_| Err(error));
                jobs.push(job(INSTRUCTIONS, "reads the brain's own", Some(last)));
                return;
            }
        };
        if !is_trial {
            // One that is gone, or reads again, has nothing left to say.
            let is_known = |name: &str| {
                JOBS.iter().any(|(job, _)| *job == name)
                    || all.iter().any(|known| known.name == name)
                    || faulty.iter().any(|(known, _)| known == name)
            };
            self.note(|known| {
                known.last.retain(|name, _| is_known(name));
                known.followed.retain(|name, _| is_known(name));
            });
        }
        let is_asked = |name: &str| only.is_none_or(|only| only == name);
        for (name, left) in faulty.iter().filter(|(name, _)| is_asked(name)) {
            let error = Error::new("bad_instruction", format!("{}: {}", left.path, left.why));
            let last = self.runs(name, is_trial, |_| Err(error));
            jobs.push(job(name, format!("as {} says", left.path), Some(last)));
        }
        let today = day_of(&Zoned::now(), self.at);
        for one in all.iter().filter(|one| is_asked(&one.name)) {
            self.catch_up(&one.name);
            let mut followed = self.known().followed.get(&one.name).cloned();
            // One of a day to come is from when the clock was ahead.
            if let Some(it) = followed.as_mut().filter(|it| it.day > today) {
                it.day = yesterday(today);
            }
            if is_due {
                let before = followed
                    .as_ref()
                    .map_or_else(|| yesterday(today), |it| it.day);
                if followed.is_none() {
                    let first = Followed {
                        day: before,
                        ..Followed::default()
                    };
                    self.note(|known| {
                        known.followed.insert(one.name.clone(), first);
                    });
                }
                if !is_day(&one.days, before, today) {
                    continue;
                }
            }
            let mut last = self.runs(&one.name, is_trial, |tended| {
                self.follow(one, followed.as_ref(), today, is_trial, tended)
            });
            // Now, so that no commit of another day is taken for its own.
            if last.fault.is_some() && !is_trial {
                self.catch_up(&one.name);
                last = self.known().last.get(&one.name).cloned().unwrap_or(last);
            }
            jobs.push(job(&one.name, does(one), Some(last)));
        }
    }

    /// Has the agent follow one instruction, and notes how far it is.
    fn follow(
        &self,
        one: &Instruction,
        followed: Option<&Followed>,
        today: Date,
        is_trial: bool,
        tended: &mut Tended,
    ) -> Result<(), Error> {
        let start = (self.brain.head()?)
            .ok_or_else(|| Error::new("no_repository", "the brain has no commit yet"))?;
        let since = followed.and_then(|it| Some((it.commit.as_deref()?, it.own.as_deref())));
        // Those it was not given before come first.
        let (unread, mut again) = followed
            .map(|it| (it.unread.clone(), it.again.clone()))
            .unwrap_or_default();
        let mut given = (self.brain).given(one, &start, since, &unread, tended)?;
        let mut unread = given.split_off(given.len().min(PAGES));
        if !unread.is_empty() {
            let (rest, all) = (unread.len(), unread.len() + given.len());
            tended.told.push(format!(
                "it was given {PAGES} of {all} pages; the other {rest} come next time"
            ));
        }
        if !is_trial {
            let begun = Begun {
                day: today,
                commit: start.clone(),
                unread: unread.clone(),
            };
            self.note(|known| {
                let first = Followed {
                    day: yesterday(today),
                    ..Followed::default()
                };
                let followed = known.followed.entry(one.name.clone()).or_insert(first);
                followed.begun = Some(begun);
            });
        }
        let mut own = None;
        // With nothing new to look at, no agent is asked.
        if one.given.is_empty() || !given.is_empty() {
            let proposed = self.tender.propose(one, &given, &self.stops)?;
            tended.left.extend(proposed.left);
            let way = self.way(is_trial);
            own = (self.brain).carry_out(one, &start, &proposed.changes, way, tended)?;
            if !tended.done.is_empty() {
                again.clear();
            }
            for paths in [&mut given, &mut unread, &mut again, &mut tended.again] {
                moved_along(paths, &tended.done);
            }
            (unread, again) = next_time(&given, unread, &tended.again, &again);
        }
        if !is_trial {
            let now = Followed {
                day: today,
                commit: Some(start),
                own,
                unread,
                again,
                begun: None,
            };
            self.note(|known| {
                known.followed.insert(one.name.clone(), now);
            });
        }
        Ok(())
    }

    /// Takes the instruction `name` for followed when what its agent proposed
    /// was committed, and the server stopped before that was noted.
    fn catch_up(&self, name: &str) {
        let begun = (self.known().followed.get(name)).and_then(|it| it.begun.clone());
        let Some(begun) = begun else { return };
        let own = match self.brain.tended_since(name, &begun.commit) {
            Ok(own) => own,
            Err(error) => {
                eprintln!("brain: tending: {name}: {}", error.message);
                return;
            }
        };
        self.note(|known| {
            let Some(own) = own else {
                if let Some(followed) = known.followed.get_mut(name) {
                    followed.begun = None;
                }
                return;
            };
            if let Some(last) = known.last.get_mut(name) {
                last.fault = None;
                last.ended.get_or_insert_with(now);
                let text = format!("it was cut off as it ended; commit {own} has what it did");
                last.told.push(text);
            }
            let followed = Followed {
                day: begun.day,
                commit: Some(begun.commit),
                own: Some(own),
                unread: begun.unread,
                again: Vec::new(),
                begun: None,
            };
            known.followed.insert(name.to_owned(), followed);
        });
    }

    fn way(&self, is_trial: bool) -> Way<'_> {
        Way {
            is_trial,
            stops: &self.stops,
        }
    }

    /// Does the job `name` to its end, and notes how that was. One that breaks
    /// holds up no other, and is told as a failure.
    fn runs(
        &self,
        name: &str,
        is_trial: bool,
        work: impl FnOnce(&mut Tended) -> Result<(), Error>,
    ) -> Tending {
        let mut last = Tending {
            began: now(),
            ..Tending::default()
        };
        let keep = |last: &Tending| {
            if !is_trial {
                self.note(|known| {
                    known.last.insert(name.to_owned(), last.clone());
                });
            }
        };
        keep(&last);
        let mut tended = Tended::default();
        let ended = catch_unwind(AssertUnwindSafe(|| work(&mut tended)));
        last.fault = match ended {
            Ok(ended) => ended.err().map(|error| one_line(&error.message)),
            Err(_) => Some("it broke off; the server's log says where".into()),
        };
        (last.done, last.left, last.told) = told(tended);
        last.ended = Some(now());
        keep(&last);
        last
    }

    pub fn shown(&self) -> TendingShown {
        let standing = self.brain.instructions();
        let known = self.known();
        let last = |name: &str| known.last.get(name).cloned();
        let mut jobs: Vec<TendingJob> = (JOBS.iter())
            .map(|(name, does)| TendingJob {
                idle: self.idle(name),
                ..job(name, *does, last(name))
            })
            .collect();
        match standing {
            Ok(standing) => {
                let read = standing.all.iter();
                jobs.extend(read.map(|one| job(&one.name, does(one), last(&one.name))));
                jobs.extend(standing.faulty.iter().map(|(name, left)| TendingJob {
                    idle: Some(format!("it cannot be followed: {}", left.why)),
                    ..job(name, format!("as {} says", left.path), None)
                }));
            }
            Err(error) => jobs.push(TendingJob {
                idle: Some(error.message),
                ..job(INSTRUCTIONS, "reads the brain's own", None)
            }),
        }
        TendingShown {
            at: self.time(),
            jobs,
        }
    }

    /// Why one of the program's own jobs has nothing to do in this brain.
    fn idle(&self, name: &str) -> Option<String> {
        (name == SOURCES && !self.brain.files_sources()).then(|| {
            "brain.toml names no folder for them: [tending] sources = \
             \"records/sources/{subject}\""
                .to_owned()
        })
    }

    fn time(&self) -> Option<String> {
        self.at.map(|at| at.strftime("%H:%M").to_string())
    }

    /// The jobs that did not end well when they last ran.
    pub fn fault(&self) -> Option<String> {
        let known = self.known();
        let unkept = known.unkept.iter().map(|why| format!("writing {why}"));
        let failed: Vec<String> = (known.last.iter())
            .filter_map(|(name, last)| {
                let why = last.fault.as_ref()?;
                Some(format!("{name}, begun {}: {why}", last.began))
            })
            .chain(unkept)
            .collect();
        (!failed.is_empty()).then(|| {
            format!(
                "The gardener failed: {}. To try again: brain tend now",
                failed.join("; ")
            )
        })
    }
}

fn job(name: &str, does: impl Into<String>, last: Option<Tending>) -> TendingJob {
    TendingJob {
        name: name.to_owned(),
        does: does.into(),
        idle: None,
        last,
    }
}

fn does(one: &Instruction) -> String {
    let days = match one.days.is_empty() {
        true => "each day".to_owned(),
        false => format!("on {}", one.days.join(", ")),
    };
    format!("has your agent do what {} says, {days}", one.path)
}

/// Whether one of `days` came after the day `before`, up to `today`. None
/// named is each.
fn is_day(days: &[String], before: Date, today: Date) -> bool {
    let mut day = today;
    // A week has them all.
    for _ in 0..7 {
        if day <= before {
            return false;
        }
        let name = day.strftime("%A").to_string().to_lowercase();
        if days.is_empty() || days.contains(&name) {
            return true;
        }
        day = yesterday(day);
    }
    false
}

/// The day whose work it is at `now`: until its time comes, the day before's.
fn day_of(now: &Zoned, at: Option<Time>) -> Date {
    match at.is_some_and(|at| now.time() < at) {
        true => yesterday(now.date()),
        false => now.date(),
    }
}

fn yesterday(day: Date) -> Date {
    day.yesterday().unwrap_or(day)
}

/// How long until a day's work is due, or none when it is now: the time came
/// after `last`.
fn due(now: &Zoned, at: Time, last: Option<Timestamp>) -> Option<Duration> {
    let on = |day: &Zoned| {
        day.date()
            .to_datetime(at)
            .to_zoned(day.time_zone().clone())
            .ok()
    };
    let latest = on(now)
        .filter(|today| today <= now)
        .or_else(|| on(&now.checked_sub(1.day()).ok()?))?;
    if last.is_none_or(|last| last < latest.timestamp()) {
        return None;
    }
    let next = on(now)
        .filter(|today| today > now)
        .or_else(|| on(&now.checked_add(1.day()).ok()?));
    let wait = next.and_then(|next| Duration::try_from(now.duration_until(&next)).ok());
    Some(wait.unwrap_or(LOOK))
}

fn now() -> String {
    let now = Timestamp::now();
    now.round(Unit::Second).unwrap_or(now).to_string()
}

/// Follows the pages at `paths` to where they were moved.
fn moved_along(paths: &mut [String], done: &[Moved]) {
    for path in paths {
        if let Some(moved) = done.iter().find(|moved| moved.path == *path) {
            path.clone_from(&moved.to);
        }
    }
}

/// What an agent that was `given` these pages is given next time: the `rest`
/// it was not given now, then those with a change that has to wait, `refused`.
/// Where that change was to another page, any of those given may be the reason
/// for it: they all come again, but for those that did so `again` already. Says
/// also which are given again for that.
fn next_time(
    given: &[String],
    rest: Vec<String>,
    refused: &[String],
    again: &[String],
) -> (Vec<String>, Vec<String>) {
    let is_of_another = refused.iter().any(|path| !given.contains(path));
    let mut twice: Vec<String> = (again.iter())
        .filter(|path| rest.contains(path))
        .cloned()
        .collect();
    let mut unread = rest;
    for path in given {
        let is_for_another = is_of_another && !again.contains(path);
        if is_for_another && !refused.contains(path) {
            twice.push(path.clone());
        }
        if is_for_another || refused.contains(path) {
            unread.push(path.clone());
        }
    }
    (unread, twice)
}

/// As it is kept and shown: each text is one line without control characters,
/// as an agent may have written some of it, or of what an error quotes.
fn told(tended: Tended) -> (Vec<TendedPage>, Vec<LeftPage>, Vec<String>) {
    let done = (tended.done.into_iter()).map(|moved| TendedPage {
        path: moved.path,
        to: moved.to,
        parts: moved.parts,
        why: moved.why,
        commit: moved.commit,
    });
    let left = (tended.left.into_iter()).map(|left| LeftPage {
        path: one_line(&left.path),
        why: one_line(&left.why),
    });
    let told = tended.told.iter().map(|line| one_line(line));
    (done.collect(), left.collect(), told.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instruction_is_followed_on_its_days_and_made_up_for() {
        let date = |text: &str| -> Date { text.parse().unwrap() };
        // 2030-01-07 is a Monday.
        for (days, before, today, is) in [
            (&[][..], "2030-01-07", "2030-01-08", true),
            (&[], "2030-01-08", "2030-01-08", false),
            (&["monday"], "2030-01-06", "2030-01-07", true),
            (&["monday"], "2030-01-07", "2030-01-08", false),
            (&["monday"], "2030-01-05", "2030-01-09", true),
            (&["monday"], "2030-01-07", "2030-01-13", false),
            (&["monday", "friday"], "2030-01-07", "2030-01-11", true),
            (&["monday"], "2029-01-01", "2030-01-13", true),
        ] {
            let days: Vec<String> = days.iter().map(|day| (*day).to_owned()).collect();
            assert_eq!(
                is_day(&days, date(before), date(today)),
                is,
                "{days:?} {today}"
            );
        }
    }

    #[test]
    fn what_has_to_wait_is_given_again_behind_the_rest() {
        let all = |names: &str| -> Vec<String> { names.split(' ').map(str::to_owned).collect() };
        for (rest, refused, again, unread, twice) in [
            ("c d", "b", "", "c d b", ""),
            // A change to x: any of those given may be why.
            ("c d", "x", "", "c d a b", "a b"),
            ("c d", "x b", "", "c d a b", "a"),
            // Once more, and not for ever.
            ("c d", "x", "a b", "c d", ""),
            ("c d", "x b", "a b", "c d b", ""),
            ("c d", "x", "a d", "c d b", "d b"),
        ] {
            let of = |names: &str| match names {
                "" => Vec::new(),
                names => all(names),
            };
            let next = next_time(&all("a b"), of(rest), &of(refused), &of(again));
            assert_eq!(next, (of(unread), of(twice)), "{rest}, {refused}, {again}");
        }
    }

    /// The note moved, and a change to a page that it is about has to wait.
    #[test]
    fn a_page_that_moved_is_given_again_where_it_is() {
        let moved = Moved {
            path: "inbox/note.md".into(),
            to: "notes/note.md".into(),
            parts: None,
            why: None,
            commit: None,
        };
        let mut given = ["inbox/note.md", "inbox/other.md"].map(String::from);
        moved_along(&mut given, &[moved]);
        assert_eq!(given, ["notes/note.md", "inbox/other.md"]);
        let (unread, _) = next_time(&given, Vec::new(), &["notes/topic.md".into()], &[]);
        assert_eq!(unread, given);
    }

    #[test]
    fn work_made_up_for_in_the_morning_is_the_day_befores() {
        let now: Zoned = "2030-01-08T08:00[Europe/Helsinki]".parse().unwrap();
        for (at, day) in [
            (Some("23:50"), "2030-01-07"),
            (Some("03:30"), "2030-01-08"),
            (None, "2030-01-08"),
        ] {
            let at = at.map(|at| at.parse().unwrap());
            assert_eq!(day_of(&now, at).to_string(), day);
        }
    }

    #[test]
    fn a_days_work_is_due_once_and_made_up_for() {
        let at: Time = "03:30".parse().unwrap();
        let zoned = |text: &str| -> Zoned { text.parse().unwrap() };
        let hours = |count: u64| Some(Duration::from_secs(count * 3600));
        for (now, last, wait) in [
            (
                "2030-01-02T03:29",
                "2030-01-01T03:30",
                Some(Duration::from_secs(60)),
            ),
            ("2030-01-02T03:30", "2030-01-01T03:30", None),
            // It ran late, as the machine was off, and is due again as ever.
            ("2030-01-02T09:30", "2030-01-01T03:30", None),
            ("2030-01-02T09:30", "2030-01-02T09:00", hours(18)),
            // Turned on after its time, and seen again before the next.
            ("2030-01-02T01:30", "2030-01-01T20:00", hours(2)),
            ("2030-01-05T01:30", "2030-01-01T20:00", None),
            // The night when that time does not come: summer time begins.
            ("2030-03-31T02:30", "2030-03-30T03:30", hours(1)),
        ] {
            let now = zoned(&format!("{now}[Europe/Helsinki]"));
            let last = zoned(&format!("{last}[Europe/Helsinki]")).timestamp();
            assert_eq!(due(&now, at, Some(last)), wait, "{now}");
        }
    }
}
