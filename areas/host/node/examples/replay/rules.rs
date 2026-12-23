//! The same jobs, asked at the same times, admitted by one rule or another.
//! Waiting jobs are looked at every five seconds and whenever a job asks,
//! starts or ends.

use std::collections::{BTreeMap, HashMap};

use ahjo_admission::estimate::{self, Ended};
use ahjo_admission::{
    Answer, CardNeed, Class, Granted, Ledger, Needs, Readings, Request, Settings, decide,
};

use crate::record::{Job, Machine};

const LOOK_MS: u64 = 5_000;
/// What heavy counts in.
const MIB: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// heavy's and gpu-lock's, as `/srv/tools/heavy/heavy` (`admit`) and
    /// `/srv/gpu-lock/gpu_claims.py` (`decide`) had them on 2026-12-22. Left
    /// out: what gpu-lock does about a lock held by a program it does not
    /// manage, and its three passes.
    HeavyAndGpuLock {
        /// [`Job::used_by_heavys_count`].
        active_percent: u64,
    },
    Host(Estimate),
}

/// What Host reserves for a job of a known kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Estimate {
    /// The largest of its kind's last ten ended jobs, and a quarter more.
    LastTen,
    /// The same of all its kind's ended jobs.
    All,
    /// What it declared: no estimate.
    Declared,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// When each job started; `None` when it was refused or never did.
    pub started: Vec<Option<u64>>,
    /// What was reserved for each.
    pub hold: Vec<u64>,
    /// The jobs turned away, when, and why.
    pub refused: Vec<(usize, u64, String)>,
}

#[derive(Clone, Copy)]
struct Waiting {
    job: usize,
    /// When its graphics card claim was granted, under gpu-lock.
    card_at: Option<u64>,
}

struct Replay<'a> {
    jobs: &'a [Job],
    machine: &'a Machine,
    settings: &'a Settings,
    now: u64,
    waiting: Vec<Waiting>,
    /// The running jobs, by when each started.
    running: BTreeMap<usize, u64>,
    ended: HashMap<&'a str, Vec<Ended>>,
    /// heavy's queue: who holds its lock.
    in_front: Option<usize>,
    card_shared: u64,
    active_percent: u64,
    outcome: Outcome,
}

pub fn replay(jobs: &[Job], machine: &Machine, settings: &Settings, rule: Rule) -> Outcome {
    let mut replay = Replay {
        jobs,
        machine,
        settings,
        now: 0,
        waiting: Vec::new(),
        running: BTreeMap::new(),
        ended: HashMap::new(),
        in_front: None,
        card_shared: 0,
        active_percent: 0,
        outcome: Outcome {
            started: vec![None; jobs.len()],
            hold: jobs.iter().map(|job| job.declared).collect(),
            refused: Vec::new(),
        },
    };
    let Some(last_ask) = jobs.last().map(|job| job.asked_at) else {
        return replay.outcome;
    };
    // A job that never fits would wait for ever.
    let stop = last_ask + 24 * 3_600_000;
    let mut next_job = 0;
    loop {
        let mut next = jobs.get(next_job).map_or(u64::MAX, |job| job.asked_at);
        for (&job, &started) in &replay.running {
            next = next.min(started + jobs[job].ran_ms);
        }
        if !replay.waiting.is_empty() {
            next = next.min((replay.now / LOOK_MS + 1) * LOOK_MS);
        }
        if next == u64::MAX || next > stop {
            return replay.outcome;
        }
        replay.now = next.max(replay.now);
        replay.end_jobs();
        while jobs
            .get(next_job)
            .is_some_and(|job| job.asked_at <= replay.now)
        {
            replay.waiting.push(Waiting {
                job: next_job,
                card_at: None,
            });
            next_job += 1;
        }
        let now = replay.now;
        replay
            .waiting
            .retain(|waiting| jobs[waiting.job].left_at.is_none_or(|left| now < left));
        match rule {
            Rule::HeavyAndGpuLock { active_percent } => {
                replay.active_percent = active_percent;
                replay.old_tools();
            }
            Rule::Host(estimate) => replay.host(estimate),
        }
    }
}

impl<'a> Replay<'a> {
    fn end_jobs(&mut self) {
        let (jobs, now) = (self.jobs, self.now);
        self.running.retain(|&job, &mut started| {
            let job = &jobs[job];
            let runs = started + job.ran_ms > now;
            if !runs && !job.samples.is_empty() {
                let held = |s: &crate::record::Sample| s.hard + s.swap + s.mapped;
                self.ended.entry(&job.kind).or_default().push(Ended {
                    lasted_ms: job.ran_ms,
                    most_held: job.samples.iter().map(held).max().unwrap_or(0),
                    most_kept: job.samples.iter().map(|s| s.hard).max().unwrap_or(0),
                    memory_peak: job.memory_peak,
                    ceiling: job.declared,
                    hit_ceiling: job.hit_ceiling,
                    was_killed_for_memory: job.was_killed_for_memory,
                });
            }
            runs
        });
    }

    fn start(&mut self, job: usize) {
        self.waiting.retain(|waiting| waiting.job != job);
        if self.in_front == Some(job) {
            self.in_front = None;
        }
        // A card job under the old tools started when its card was granted;
        // its wait for memory is no part of its run.
        self.outcome.started[job] = Some(self.now);
        self.running.insert(job, self.now);
    }

    fn refuse(&mut self, job: usize, why: String) {
        self.waiting.retain(|waiting| waiting.job != job);
        self.outcome.refused.push((job, self.now, why));
    }

    /// Memory running jobs hold that cannot be dropped.
    fn hard(&self) -> u64 {
        let of = |(&job, &started): (&usize, &u64)| self.jobs[job].hard(self.now - started);
        self.running.iter().map(of).sum()
    }

    fn wsl_available(&self) -> u64 {
        let without = self.machine.wsl_without_jobs(self.now);
        without.saturating_sub(self.hard())
    }

    // --- heavy and gpu-lock -------------------------------------------

    fn old_tools(&mut self) {
        while let Some(job) = self.card_goes_to() {
            if self.active_cards().is_empty() {
                let free = self.machine.card_free_without_jobs(self.now).unwrap_or(0);
                self.card_shared = free.saturating_sub(self.settings.card_headroom);
            }
            let waiting = self.waiting.iter_mut().find(|w| w.job == job).unwrap();
            waiting.card_at = Some(self.now);
        }
        // Jobs that need no slot ask again and again, in no queue.
        for waiting in self.waiting.clone() {
            let job = &self.jobs[waiting.job];
            if job.takes_slot || job.card.is_some() && waiting.card_at.is_none() {
                continue;
            }
            let asked = waiting.card_at.unwrap_or(job.asked_at);
            if job.declared == 0 || self.heavy_fits(job) {
                self.start(waiting.job);
            } else if job
                .gives_up_after_ms
                .is_some_and(|after| self.now - asked >= after)
            {
                self.refuse(waiting.job, "heavy scope gave up".into());
            }
        }
        // Then the queue: the one in front holds it, else in turn.
        let mut queue: Vec<usize> = self
            .waiting
            .iter()
            .map(|waiting| waiting.job)
            .filter(|&job| self.jobs[job].takes_slot)
            .collect();
        queue.sort_by_key(|&job| (self.in_front != Some(job), self.jobs[job].asked_at));
        for index in queue {
            let job = &self.jobs[index];
            let slots = self.running.keys().filter(|&&r| self.jobs[r].takes_slot);
            if slots.count() >= self.settings.all_core_jobs {
                self.in_front = Some(index);
                return;
            }
            if self.heavy_fits(job) {
                self.start(index);
                continue;
            }
            let most = (self.wsl_available() + self.pool_used())
                .saturating_sub(self.settings.wsl_floor)
                .min(self.settings.pool);
            let is_old = self.now - job.asked_at >= self.settings.front_after_ms;
            if is_old && most >= job.declared && self.windows_fit(job) {
                self.in_front = Some(index);
                return;
            }
        }
    }

    fn pool_used(&self) -> u64 {
        let of = |(&job, &started): (&usize, &u64)| self.heavys_count(job, started);
        self.running.iter().map(of).sum::<u64>() + self.pool_other()
    }

    fn heavys_count(&self, job: usize, started: u64) -> u64 {
        self.jobs[job].used_by_heavys_count(self.now - started, self.active_percent)
    }

    /// heavy counts whole mebibytes, and what finished jobs left rounded up,
    /// but nothing of theirs in an empty pool.
    fn pool_other(&self) -> u64 {
        if self.running.is_empty() {
            return 0;
        }
        self.machine.pool_other(self.now).div_ceil(MIB) * MIB
    }

    fn windows_fit(&self, job: &Job) -> bool {
        let ramping: u64 = self
            .running
            .iter()
            .filter(|&(_, &started)| self.now - started < self.settings.windows_ramp_ms)
            .map(|(&running, _)| self.jobs[running].windows)
            .sum();
        let ramping = if job.windows > 0 { ramping } else { 0 };
        let needed = self.settings.windows_floor + job.windows + ramping;
        // Not asked is no reason to wait, to heavy.
        let available = self.machine.windows_available(self.now);
        available.is_none_or(|available| available >= needed)
    }

    fn heavy_fits(&self, job: &Job) -> bool {
        let held = |(&running, &started): (&usize, &u64)| {
            let used = self.heavys_count(running, started);
            self.jobs[running].declared.saturating_sub(used)
        };
        let pending: u64 = self.running.iter().map(held).sum();
        self.pool_used() + pending + job.declared <= self.settings.pool
            && self.wsl_available() >= self.settings.wsl_floor + job.declared + pending
            && self.windows_fit(job)
    }

    /// The cards granted now, running or waiting for memory.
    fn active_cards(&self) -> Vec<CardNeed> {
        let running = self.running.keys().copied();
        let holding = self.waiting.iter().filter(|w| w.card_at.is_some());
        running
            .chain(holding.map(|w| w.job))
            .filter_map(|job| self.jobs[job].card)
            .collect()
    }

    /// The first request in gpu-lock's queue, if it fits: no other may.
    fn card_goes_to(&self) -> Option<usize> {
        let queue = self.waiting.iter().filter(|w| w.card_at.is_none());
        let first = queue
            .map(|w| w.job)
            .filter(|&job| self.jobs[job].card.is_some())
            .min_by_key(|&job| (!self.jobs[job].user_waits, self.jobs[job].asked_at))?;
        let active = self.active_cards();
        let fits = match self.jobs[first].card? {
            CardNeed::Whole => active.is_empty(),
            CardNeed::Memory(need) => {
                let mut claimed = 0;
                for card in &active {
                    match card {
                        CardNeed::Whole => return None,
                        CardNeed::Memory(memory) => claimed += memory,
                    }
                }
                let free = self.machine.card_free_without_jobs(self.now)?;
                let shared = if active.is_empty() {
                    free.saturating_sub(self.settings.card_headroom)
                } else {
                    self.card_shared
                };
                claimed + need <= shared
            }
        };
        fits.then_some(first)
    }

    // --- Host ---------------------------------------------------------

    fn needs(&self, index: usize, estimate: Estimate) -> Needs {
        let job = &self.jobs[index];
        let ended = self.ended.get(job.kind.as_str());
        let ended = ended.map_or(&[][..], |ended| ended);
        let estimated = match estimate {
            Estimate::Declared => None,
            Estimate::LastTen => {
                let ten = &ended[ended.len().saturating_sub(10)..];
                estimate::hold(ten, job.declared)
            }
            Estimate::All => estimate::hold(ended, job.declared),
        };
        let (hold, ceiling) = job
            .stated
            .unwrap_or((estimated.unwrap_or(job.declared), job.declared));
        Needs {
            hold,
            ceiling,
            windows: job.windows,
            card: job.card,
            all_cores: job.takes_slot,
        }
    }

    fn host(&mut self, estimate: Estimate) {
        let requests: Vec<Request> = self
            .waiting
            .iter()
            .map(|waiting| {
                let job = &self.jobs[waiting.job];
                Request {
                    id: waiting.job.to_string(),
                    class: if job.user_waits {
                        Class::User
                    } else {
                        Class::Agent
                    },
                    asked_at: job.asked_at,
                    repeated_at: self.now,
                    needs: self.needs(waiting.job, estimate),
                    is_change: false,
                }
            })
            .collect();
        let mut waiting = requests;
        waiting.sort_by_key(|request| (request.class, request.asked_at));
        'again: loop {
            let ledger = Ledger {
                granted: self
                    .running
                    .iter()
                    .map(|(&job, &started)| Granted {
                        id: job.to_string(),
                        granted_at: started,
                        needs: Needs {
                            hold: self.outcome.hold[job],
                            ceiling: self.jobs[job].declared,
                            windows: self.jobs[job].windows,
                            card: self.jobs[job].card,
                            all_cores: self.jobs[job].takes_slot,
                        },
                    })
                    .collect(),
                waiting: waiting.clone(),
                card_reserved: None,
                card_shared: self.card_shared,
            };
            let readings = self.readings();
            for (at, request) in waiting.iter().enumerate() {
                let index: usize = request.id.parse().unwrap();
                match decide(&ledger, &readings, self.settings, request, self.now) {
                    Answer::Grant { card_shared } => {
                        self.card_shared = card_shared.unwrap_or(self.card_shared);
                        self.outcome.hold[index] = request.needs.hold;
                        self.start(index);
                        waiting.remove(at);
                        continue 'again;
                    }
                    Answer::Refuse(short, _) => {
                        self.refuse(index, format!("{short:?}"));
                        waiting.remove(at);
                        continue 'again;
                    }
                    Answer::Wait { .. } => {}
                }
            }
            return;
        }
    }

    fn readings(&self) -> Readings {
        let held = |(&job, &started): (&usize, &u64)| {
            (job.to_string(), self.jobs[job].held(self.now - started))
        };
        let card_used: u64 = self
            .running
            .keys()
            .filter_map(|&job| match self.jobs[job].card {
                Some(CardNeed::Memory(memory)) => Some(memory),
                _ => None,
            })
            .sum();
        let card_free = self.machine.card_free_without_jobs(self.now);
        Readings {
            held: self.running.iter().map(held).collect(),
            pool_other: Some(self.pool_other()),
            wsl_available: Some(self.wsl_available()),
            windows_available: self.machine.windows_available(self.now),
            card_total: Some(self.machine.card_total),
            card_free: card_free.map(|free| free.saturating_sub(card_used)),
            ..Readings::default()
        }
    }
}
