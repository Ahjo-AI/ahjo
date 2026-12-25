//! What was read of the machine, each value with the time it was read. The
//! caller reads before the lock is taken, so one that got old while it
//! waited for the lock is taken as not read: the request waits, in its place.

use std::collections::BTreeMap;

use ahjo_admission as engine;
use ahjo_admission::Needs;
use ahjo_host_contract::claims;
use ahjo_host_contract::record::Measured;

use super::ledger::Ledger;
use super::wait::AskWindows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken<T> {
    /// When the reading began, on [`super::clock_ms`].
    pub at: u64,
    pub value: T,
}

/// Each none where nothing answered. Read them in this order: free memory
/// in WSL changes fastest. Read them anew each time: with one from before the
/// last grant ended, a request may have to look again
/// ([`Readings::is_of_now`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Readings {
    pub windows: Option<Taken<Windows>>,
    /// How that was read: `UnlessRecent` where it is an earlier answer.
    pub windows_asked: AskWindows,
    /// None too where nobody needs the card, and it was not asked.
    pub card: Option<Taken<Card>>,
    /// Why the card is not to be waited for: it has failed again and again.
    pub card_fails: Option<String>,
    pub pool: Option<Taken<Pool>>,
    pub wsl_available: Option<Taken<u64>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Windows {
    Memory {
        total: u64,
        available: u64,
    },
    /// It cannot be asked at all, which a job that needs none of its memory
    /// does not wait for.
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    pub total: u64,
    pub free: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pool {
    /// What each group holds that had a grant when the ledger was read, by
    /// claim; none where it did not answer. A grant left out had no group
    /// yet, and all it was promised is taken as still to come.
    pub held: BTreeMap<String, Option<u64>>,
    /// [`engine::Readings::pool_other`].
    pub other: u64,
}

/// How old each reading may be when the lock is held, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ages {
    pub windows: u64,
    pub card: u64,
    pub pool: u64,
    pub wsl: u64,
}

impl Default for Ages {
    fn default() -> Ages {
        Ages {
            windows: 30_000,
            card: 10_000,
            pool: 5_000,
            wsl: 5_000,
        }
    }
}

/// The reading's value while it is no older than `most`. One from after
/// `now` is on another clock, so its age is not known.
fn fresh<T>(taken: &Option<Taken<T>>, most: u64, now: u64) -> Result<&T, String> {
    let taken = taken.as_ref().ok_or("did not answer")?;
    match now.checked_sub(taken.at) {
        Some(age) if age <= most => Ok(&taken.value),
        Some(age) => Err(format!("read {age} ms before, the most is {most}")),
        None => Err("read later than now".into()),
    }
}

/// Whether the readings tell of the ledger as it is, or of an earlier one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IsOfNow {
    pub memory: bool,
    pub windows: bool,
    pub card: bool,
    /// From after a change last gave back memory, or some of the card.
    pub memory_given_back: bool,
    pub card_given_back: bool,
}

impl IsOfNow {
    pub fn covers(self, needs: &Needs) -> bool {
        self.memory && self.windows && (self.card || needs.card.is_none())
    }

    /// Whether what they show to be free may be given to who asks for `needs`.
    pub fn may_give(self, needs: &Needs) -> bool {
        self.memory_given_back && (self.card_given_back || needs.card.is_none())
    }
}

impl Readings {
    /// Between the reading and the lock a grant can end, whose memory was
    /// read as used and is nobody's now; and one can be confirmed and filled,
    /// whose group was not read. Then too little seems free, never too much,
    /// so room may be given by such readings; that a request would not fit
    /// alone, and what the jobs to come may share of the card, may not be told
    /// by them.
    ///
    /// Too much can seem free where a job gave room back by a change: read
    /// before it had filled what it was given, it counts at the little it held
    /// then, and its larger hold no longer covers the rest. By readings from
    /// before that nothing is given ([`IsOfNow::may_give`]).
    ///
    /// What did not answer, or is too old, is not of an earlier ledger: the
    /// decision knows it is missing.
    pub(super) fn is_of_now(&self, ledger: &Ledger, ages: &Ages, now: u64) -> IsOfNow {
        fn is_after<T>(taken: &Option<Taken<T>>, most: u64, then: u64, now: u64) -> bool {
            let read = taken.as_ref().filter(|_| fresh(taken, most, now).is_ok());
            // What is later than now was before the machine last started.
            read.is_none_or(|read| read.at > then || then > now)
        }
        let is_held_read = fresh(&self.pool, ages.pool, now).map_or(true, |pool| {
            let mut confirmed = ledger.granted.iter().filter(|grant| grant.group.is_some());
            confirmed.all(|grant| pool.held.contains_key(&grant.claim))
        });
        let given_back_at = ledger.memory_given_back_at;
        let memory_given_back = is_after(&self.pool, ages.pool, given_back_at, now)
            && is_after(&self.wsl_available, ages.wsl, given_back_at, now);
        let card_given_back = is_after(&self.card, ages.card, ledger.card_given_back_at, now);
        IsOfNow {
            memory: is_held_read
                && memory_given_back
                && is_after(&self.wsl_available, ages.wsl, ledger.ended_at, now),
            windows: is_after(&self.windows, ages.windows, ledger.windows_ended_at, now),
            card: card_given_back && is_after(&self.card, ages.card, ledger.card_ended_at, now),
            memory_given_back,
            card_given_back,
        }
    }

    /// What of them may be used at `now`, for the decision and as the claim's
    /// lines tell it.
    pub(super) fn at(
        &self,
        now: u64,
        ages: &Ages,
        ledger: &Ledger,
    ) -> (engine::Readings, claims::Readings) {
        let windows = match self.windows_asked == AskWindows::No {
            true => Err("was not asked".into()),
            false => fresh(&self.windows, ages.windows, now).copied(),
        };
        let has_no_windows = windows == Ok(Windows::Absent);
        let windows = windows.and_then(|windows| match windows {
            Windows::Memory { total, available } => Ok((total, available)),
            Windows::Absent => Err("there is no Windows to ask".into()),
        });
        let card = fresh(&self.card, ages.card, now).map_err(|why| match self.card {
            Some(_) => why,
            None => "was not asked, or did not answer".into(),
        });
        let pool = fresh(&self.pool, ages.pool, now);
        let wsl = fresh(&self.wsl_available, ages.wsl, now).copied();

        // With no reading of the pool no job answered: none is taken to hold
        // nothing.
        let mut held = BTreeMap::new();
        if let Ok(pool) = &pool {
            for grant in &ledger.granted {
                let read = pool.held.get(&grant.claim).copied();
                if let Some(bytes) = read.unwrap_or(Some(0)) {
                    held.insert(grant.claim.clone(), bytes);
                }
            }
        }
        let told = claims::Readings::Host {
            pool_held: pool
                .clone()
                .and_then(|pool| {
                    let held: Option<u64> = pool.held.values().copied().sum();
                    held.ok_or_else(|| "a job did not answer".into())
                })
                .into(),
            pool_other: pool.clone().map(|pool| pool.other).into(),
            wsl_available: wsl.clone().into(),
            windows_available: windows.clone().map(|(_, available)| available).into(),
            gpu_total: card.clone().map(|card| card.total).into(),
            gpu_free: Measured::from(card.clone().map(|card| card.free)),
            granted: ledger.granted.len() as u32,
        };
        let readings = engine::Readings {
            held,
            pool_other: pool.ok().map(|pool| pool.other),
            wsl_available: wsl.ok(),
            windows_available: windows.as_ref().ok().map(|(_, available)| *available),
            windows_total: windows.ok().map(|(total, _)| total),
            has_no_windows,
            card_total: card.clone().ok().map(|card| card.total),
            card_free: card.ok().map(|card| card.free),
        };
        (readings, told)
    }
}
