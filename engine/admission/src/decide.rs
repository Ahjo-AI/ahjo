//! The decision. A request is granted when all it needs fits at once, by
//! class and then by arrival. One that does not fit yet holds nobody up,
//! until it has waited [`Settings::front_after_ms`]: from then on what it
//! needs is kept free for it, so nothing of its class or a lower one can
//! take that. While it is the graphics card such a request lacks, only its
//! place for the card is kept: memory it cannot use yet stays open to builds.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The machine's limits and the rule's settings, in bytes and milliseconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The cap on what all jobs hold together.
    pub pool: u64,
    pub wsl_total: u64,
    /// Kept free in WSL and in Windows.
    pub wsl_floor: u64,
    pub windows_floor: u64,
    /// How long a granted job's Windows memory is taken as not yet used.
    pub windows_ramp_ms: u64,
    /// How many jobs that use every core run at once.
    pub all_core_jobs: usize,
    /// Kept free on the graphics card beside what is granted.
    pub card_headroom: u64,
    /// How long a request waits before room is kept for it.
    pub front_after_ms: u64,
    /// A request its process has not repeated for this long is ignored.
    pub repeated_within_ms: u64,
}

// Class, CardNeed and Needs are written in Host's ledger file as they are
// here: a rename is a new version of it (areas/host/node/src/admission).

/// Whose work it is, first served first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// The user's own programs.
    User,
    /// A job of an agent in an open session.
    Agent,
    /// Work that can wait.
    CanWait,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardNeed {
    Whole,
    Memory(u64),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    /// WSL memory the job holds throughout: reserved.
    pub hold: u64,
    /// The most WSL memory it may touch: enforced, not reserved.
    pub ceiling: u64,
    pub windows: u64,
    pub card: Option<CardNeed>,
    pub all_cores: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub class: Class,
    pub asked_at: u64,
    /// When its process last repeated it.
    pub repeated_at: u64,
    pub needs: Needs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Granted {
    pub id: String,
    pub granted_at: u64,
    pub needs: Needs,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    pub granted: Vec<Granted>,
    pub waiting: Vec<Request>,
    /// What the user keeps of the graphics card for themselves.
    pub card_reserved: Option<CardNeed>,
    /// What jobs may share of the card, from the grant that found it
    /// empty ([`Answer::Grant`]). Read only while a granted job uses it.
    pub card_shared: u64,
}

/// What was read just before deciding; `None` where nothing answered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Readings {
    /// Memory each granted job holds that cannot be dropped, by its id: 0
    /// for one that has not begun. A job missing here did not answer.
    pub held: BTreeMap<String, u64>,
    /// Memory in the pool that belongs to no granted job. With no process
    /// in the pool, what the kernel keeps of ended jobs is not to be
    /// counted: a job that needs the whole pool would never start.
    pub pool_other: Option<u64>,
    pub wsl_available: Option<u64>,
    pub windows_available: Option<u64>,
    pub windows_total: Option<u64>,
    /// There is no Windows to ask: a job that needs none of it does not wait
    /// for its answer.
    pub has_no_windows: bool,
    pub card_total: Option<u64>,
    pub card_free: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Limit {
    Pool,
    WslFloor,
    WindowsFloor,
    Card,
    Cores,
}

/// Why not: the limit, what the request needs of it and what there is. The
/// need counts the floor and what running jobs were promised.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortfall {
    pub limit: Limit,
    pub needed: u64,
    /// `None` when the reading did not answer.
    pub available: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Grant {
        /// What to keep as [`Ledger::card_shared`]; `None` when the job
        /// does not use the card.
        card_shared: Option<u64>,
    },
    Wait {
        short: Shortfall,
        /// It fits on its own: room is kept for a request before it.
        behind_another: bool,
    },
    /// It can never start, or could not even with every granted job gone.
    /// The card the user reserved and main memory their Windows programs
    /// use are waited for. Card memory those programs use is not: the
    /// asker is told, and can ask for less.
    Refuse(Shortfall),
}

/// The answer to `request` now. It may or may not be in `ledger.waiting`.
pub fn decide(
    ledger: &Ledger,
    readings: &Readings,
    settings: &Settings,
    request: &Request,
    now: u64,
) -> Answer {
    if let Some(short) = above_machine(settings, readings, &request.needs) {
        return Answer::Refuse(short);
    }
    let machine = Machine {
        ledger,
        readings,
        settings,
        now,
    };
    let is_old = |r: &Request| now.saturating_sub(r.asked_at) >= settings.front_after_ms;
    let alone = machine.shortfall(&[], &request.needs);
    if let Some(short) = alone {
        let unreserved = Ledger {
            card_reserved: None,
            ..ledger.clone()
        };
        let unreserved = Machine {
            ledger: &unreserved,
            ..machine
        };
        if is_old(request)
            && let Some(short) = unreserved.shortfall_if_empty(&request.needs)
            && short.available.is_some()
            && short.limit != Limit::WindowsFloor
        {
            return Answer::Refuse(short);
        }
        return Answer::Wait {
            short,
            behind_another: false,
        };
    }

    let rank = |r: &Request| (r.class, !is_old(r), r.asked_at, r.id.clone());
    let mut before: Vec<&Request> = ledger
        .waiting
        .iter()
        .filter(|other| other.id != request.id)
        .filter(|other| now.saturating_sub(other.repeated_at) <= settings.repeated_within_ms)
        .filter(|other| rank(other) < rank(request))
        .filter(|other| above_machine(settings, readings, &other.needs).is_none())
        .collect();
    before.sort_by_key(|other| rank(other));
    let mut kept: Vec<Needs> = Vec::new();
    for other in before {
        // Room is kept for one that starts now, and for an old one that
        // could start once running jobs end.
        if machine.shortfall(&kept, &other.needs).is_none() {
            kept.push(other.needs.clone());
        } else if is_old(other) && machine.may_start_if_empty(&other.needs) {
            let card = other.needs.card;
            let lacks_card = card
                .and_then(|card| machine.card_shortfall(&kept, card))
                .is_some_and(|short| short.available.is_some());
            kept.push(match lacks_card {
                true => Needs {
                    hold: 0,
                    ceiling: 0,
                    windows: 0,
                    all_cores: false,
                    card,
                },
                false => other.needs.clone(),
            });
        }
    }
    match machine.shortfall(&kept, &request.needs) {
        Some(short) => Answer::Wait {
            short,
            behind_another: true,
        },
        None => Answer::Grant {
            card_shared: request.needs.card.map(|_| machine.card_shared()),
        },
    }
}

/// What the request asks beyond what the machine has at all.
fn above_machine(settings: &Settings, readings: &Readings, needs: &Needs) -> Option<Shortfall> {
    let over = |limit, needed, available: u64| {
        (needed > available).then_some(Shortfall {
            limit,
            needed,
            available: Some(available),
        })
    };
    let most = needs.hold.max(needs.ceiling);
    over(Limit::Pool, most, settings.pool)
        .or_else(|| {
            let room = settings.wsl_total.saturating_sub(settings.wsl_floor);
            over(Limit::WslFloor, needs.hold, room)
        })
        .or_else(|| {
            let total = readings.windows_total.filter(|_| needs.windows > 0)?;
            let room = total.saturating_sub(settings.windows_floor);
            over(Limit::WindowsFloor, needs.windows, room)
        })
        .or_else(|| match (needs.card, readings.card_total) {
            (Some(CardNeed::Memory(need)), Some(total)) => over(
                Limit::Card,
                need,
                total.saturating_sub(settings.card_headroom),
            ),
            _ => None,
        })
}

#[derive(Clone, Copy)]
struct Machine<'a> {
    ledger: &'a Ledger,
    readings: &'a Readings,
    settings: &'a Settings,
    now: u64,
}

impl Machine<'_> {
    fn held(&self, job: &Granted) -> u64 {
        self.readings.held.get(&job.id).copied().unwrap_or(0)
    }

    fn uses_card(&self) -> bool {
        self.ledger
            .granted
            .iter()
            .any(|job| job.needs.card.is_some())
    }

    /// What jobs may share of the card: what was free when the first of
    /// those running came, so memory Windows programs hold is not shared out.
    fn card_shared(&self) -> u64 {
        if self.uses_card() {
            return self.ledger.card_shared;
        }
        let free = self.readings.card_free.unwrap_or(0);
        free.saturating_sub(self.settings.card_headroom)
    }

    /// The first limit `needs` does not fit under, with `kept` set aside.
    fn shortfall(&self, kept: &[Needs], needs: &Needs) -> Option<Shortfall> {
        let short = |limit, needed, available| {
            Some(Shortfall {
                limit,
                needed,
                available,
            })
        };
        let Settings {
            pool,
            wsl_floor,
            windows_floor,
            ..
        } = *self.settings;
        let jobs = &self.ledger.granted;

        let running = jobs.iter().filter(|job| job.needs.all_cores).count();
        let cores = running + kept.iter().filter(|kept| kept.all_cores).count();
        if needs.all_cores && cores >= self.settings.all_core_jobs {
            let most = self.settings.all_core_jobs as u64;
            return short(Limit::Cores, cores as u64 + 1, Some(most));
        }

        let hold = needs.hold + kept.iter().map(|kept| kept.hold).sum::<u64>();
        let taken = jobs.iter().map(|job| job.needs.hold.max(self.held(job)));
        let other = match self.readings.pool_other {
            Some(other)
                if jobs
                    .iter()
                    .all(|job| self.readings.held.contains_key(&job.id)) =>
            {
                other
            }
            _ => return short(Limit::Pool, hold, None),
        };
        let taken = taken.sum::<u64>() + other;
        if taken + hold > pool {
            return short(Limit::Pool, hold, Some(pool.saturating_sub(taken)));
        }
        let promised = jobs
            .iter()
            .map(|job| job.needs.hold.saturating_sub(self.held(job)))
            .sum::<u64>();
        let needed = wsl_floor + promised + hold;
        if self.readings.wsl_available.is_none_or(|free| free < needed) {
            return short(Limit::WslFloor, needed, self.readings.wsl_available);
        }

        let ramping = jobs
            .iter()
            .filter(|job| self.now.saturating_sub(job.granted_at) < self.settings.windows_ramp_ms)
            .map(|job| job.needs.windows);
        // No limit of the machine bounds what a job says it needs of Windows.
        let needed = ramping.chain(kept.iter().map(|kept| kept.windows)).fold(
            windows_floor.saturating_add(needs.windows),
            u64::saturating_add,
        );
        let free = self.readings.windows_available;
        let needs_none = needs.windows == 0 && self.readings.has_no_windows;
        if !needs_none && free.is_none_or(|free| free < needed) {
            return short(Limit::WindowsFloor, needed, free);
        }
        self.card_shortfall(kept, needs.card?)
    }

    fn card_shortfall(&self, kept: &[Needs], need: CardNeed) -> Option<Shortfall> {
        let short = |needed, available| {
            Some(Shortfall {
                limit: Limit::Card,
                needed,
                available,
            })
        };
        let jobs = self.ledger.granted.iter().filter_map(|job| job.needs.card);
        let kept_jobs = kept.iter().filter_map(|kept| kept.card);
        let others: Vec<CardNeed> = jobs
            .chain(kept_jobs)
            .chain(self.ledger.card_reserved)
            .collect();
        let needed = match need {
            CardNeed::Whole => self.readings.card_total.unwrap_or(0),
            CardNeed::Memory(need) => need,
        };
        // Whose the card is needs no reading.
        if need == CardNeed::Whole && !others.is_empty() || others.contains(&CardNeed::Whole) {
            return short(needed, Some(0));
        }
        let (Some(_), Some(free)) = (self.readings.card_total, self.readings.card_free) else {
            return short(needed, None);
        };
        let CardNeed::Memory(need) = need else {
            return None;
        };
        let mut claimed = 0;
        for other in others {
            match other {
                CardNeed::Whole => {}
                CardNeed::Memory(memory) => claimed += memory,
            }
        }
        // Free now covers this job and what the user reserved: running jobs
        // have taken their part of it already.
        let not_running: u64 = kept
            .iter()
            .filter_map(|kept| kept.card)
            .chain(self.ledger.card_reserved)
            .map(|card| match card {
                CardNeed::Memory(memory) => memory,
                CardNeed::Whole => 0,
            })
            .sum();
        let shared = self.card_shared().saturating_sub(claimed);
        let now = free.saturating_sub(self.settings.card_headroom + not_running);
        (need > shared.min(now)).then_some(Shortfall {
            limit: Limit::Card,
            needed: need,
            available: Some(shared.min(now)),
        })
    }

    /// Whether `needs` would fit with every granted job gone, as far as the
    /// readings tell: one that did not answer costs nobody their place.
    fn may_start_if_empty(&self, needs: &Needs) -> bool {
        let short = self.shortfall_if_empty(needs);
        short.is_none_or(|short| short.available.is_none())
    }

    /// The limit `needs` would not fit under even with every granted job
    /// gone and what they held given back.
    fn shortfall_if_empty(&self, needs: &Needs) -> Option<Shortfall> {
        let jobs = &self.ledger.granted;
        let held: u64 = jobs.iter().map(|job| self.held(job)).sum();
        let windows = jobs.iter().map(|job| job.needs.windows);
        let windows = windows.fold(0, u64::saturating_add);
        let mut readings = self.readings.clone();
        if jobs.iter().any(|job| !readings.held.contains_key(&job.id)) {
            readings.wsl_available = None; // what would come free is not known
        }
        readings.held.clear();
        readings.pool_other = Some(0);
        readings.wsl_available = readings.wsl_available.map(|free| free + held);
        readings.windows_available = readings
            .windows_available
            .map(|free| free.saturating_add(windows));
        if self.uses_card() {
            let shared = self.ledger.card_shared + self.settings.card_headroom;
            readings.card_free = readings.card_free.map(|free| free.max(shared));
        }
        let ledger = Ledger {
            granted: Vec::new(),
            ..self.ledger.clone()
        };
        let empty = Machine {
            ledger: &ledger,
            readings: &readings,
            settings: self.settings,
            now: self.now,
        };
        empty.shortfall(&[], needs)
    }
}
