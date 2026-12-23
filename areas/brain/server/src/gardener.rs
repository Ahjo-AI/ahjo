//! The gardener: what the brain's pages need each day without anybody asking.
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
use ahjo_brain_engine::{Brain, Tended, Way};
use ahjo_core::Error;
use jiff::civil::Time;
use jiff::{Timestamp, ToSpan, Unit, Zoned};
use serde::{Deserialize, Serialize};

const EXPIRY: &str = "expiry";
const SOURCES: &str = "sources";
const JOBS: &[(&str, &str)] = &[
    (EXPIRY, "moves what no longer holds to the archive"),
    (SOURCES, "files the inbox's stored sources"),
];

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
    /// Why the file does not have this.
    #[serde(skip)]
    unkept: Option<String>,
}

pub struct Gardener {
    pub brain: Arc<Brain>,
    /// When it works each day, by this machine's time. None when it is off.
    at: Option<Time>,
    file: PathBuf,
    known: Mutex<Known>,
    /// Held while it works: it does so once at a time.
    working: Mutex<()>,
    stops: AtomicBool,
}

impl Gardener {
    pub fn open(brain: Arc<Brain>, at: Option<Time>, file: PathBuf) -> Gardener {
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
            at,
            file,
            known: Mutex::new(known),
            working: Mutex::default(),
            stops: AtomicBool::new(false),
        };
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
        if let Some(only) = only
            && !JOBS.iter().any(|(name, _)| *name == only)
        {
            let names: Vec<&str> = JOBS.iter().map(|(name, _)| *name).collect();
            let message = format!("there is no job {only}; the jobs are {}", names.join(", "));
            return Err(Error::new("bad_request", message));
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
        for (name, _) in JOBS
            .iter()
            .filter(|(name, _)| only.is_none_or(|it| it == *name))
        {
            let mut last = Tending {
                began: now(),
                ..Tending::default()
            };
            let keep = |last: &Tending| {
                if !is_trial {
                    self.note(|known| {
                        known.last.insert((*name).to_owned(), last.clone());
                    });
                }
            };
            keep(&last);
            let way = Way {
                is_trial,
                stops: &self.stops,
            };
            // One that breaks holds up no other, and is told as a failure.
            let mut tended = Tended::default();
            let ended = catch_unwind(AssertUnwindSafe(|| match *name {
                EXPIRY => self.brain.archive_expired(way, &mut tended),
                _ => self.brain.file_sources(way, &mut tended),
            }));
            last.fault = match ended {
                Ok(ended) => ended.err().map(|error| error.message),
                Err(_) => Some("it broke off; the server's log says where".into()),
            };
            (last.done, last.left, last.told) = told(tended);
            last.ended = Some(now());
            keep(&last);
            jobs.push(self.job(name, Some(last)));
        }
        Ok(TendingShown {
            at: self.time(),
            jobs,
        })
    }

    pub fn shown(&self) -> TendingShown {
        let known = self.known();
        let jobs = JOBS
            .iter()
            .map(|(name, _)| self.job(name, known.last.get(*name).cloned()));
        TendingShown {
            at: self.time(),
            jobs: jobs.collect(),
        }
    }

    fn job(&self, name: &str, last: Option<Tending>) -> TendingJob {
        let does = JOBS.iter().find(|(known, _)| *known == name);
        let is_idle = name == SOURCES && !self.brain.files_sources();
        TendingJob {
            name: name.to_owned(),
            does: does.map_or_else(String::new, |(_, does)| (*does).to_owned()),
            idle: is_idle.then(|| {
                "brain.toml names no folder for them: [tending] sources = \
                 \"records/sources/{subject}\""
                    .to_owned()
            }),
            last,
        }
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

fn told(tended: Tended) -> (Vec<TendedPage>, Vec<LeftPage>, Vec<String>) {
    let done = (tended.done.into_iter()).map(|moved| TendedPage {
        path: moved.path,
        to: moved.to,
        parts: moved.parts,
        commit: moved.commit,
    });
    let left = (tended.left.into_iter()).map(|left| LeftPage {
        path: left.path,
        why: left.why,
    });
    (done.collect(), left.collect(), tended.told)
}

#[cfg(test)]
mod tests {
    use super::*;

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
