//! What really ran, read from Host's record: each job with its samples, and
//! the machine without them.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use ahjo_admission::CardNeed;
use ahjo_host_contract::claims::{Asked, AskedHow, AskedOf, ClaimEvent, ClaimLine, GpuNeed};
use ahjo_host_contract::record::{GroupEvent, GroupSample, MachineSample, Measured};
use anyhow::{Context, Result};
use flate2::read::MultiGzDecoder;

pub const HEAVY_SLICE: &str = "heavyjobs.slice";

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// Since the job's memory was granted.
    pub after_ms: u64,
    /// Anonymous, shared and kernel memory: what cannot be dropped.
    pub hard: u64,
    pub swap: u64,
    pub mapped: u64,
    /// File pages mapped into no process.
    pub cache: u64,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub claim: String,
    pub kind: String,
    pub asked_at: u64,
    pub ran_ms: u64,
    /// What it asked of heavy; 0 when it asked for none.
    pub declared: u64,
    pub windows: u64,
    /// `heavy run`: takes one of the slots.
    pub takes_slot: bool,
    /// `heavy scope` stops waiting after this long.
    pub gives_up_after_ms: Option<u64>,
    pub card: Option<CardNeed>,
    pub user_waits: bool,
    /// From its start to its asking for memory, for a graphics card job.
    pub memory_after_ms: u64,
    pub samples: Vec<Sample>,
    pub memory_peak: u64,
    pub was_held_down: bool,
    pub real_card_wait_ms: u64,
    pub real_memory_wait_ms: u64,
    /// When an asker that was never answered was last heard of.
    pub left_at: Option<u64>,
    /// Hold and ceiling stated to Host, for a made-up job.
    pub stated: Option<(u64, u64)>,
}

impl Job {
    pub fn real_wait_ms(&self) -> u64 {
        self.real_card_wait_ms + self.real_memory_wait_ms
    }

    pub fn real_start(&self) -> u64 {
        self.asked_at + self.real_wait_ms()
    }

    /// Its last sample at or before `after_ms` since it started.
    pub fn sample(&self, after_ms: u64) -> Option<Sample> {
        let after = after_ms.checked_sub(self.memory_after_ms)?;
        let next = self.samples.partition_point(|s| s.after_ms <= after);
        next.checked_sub(1).map(|last| self.samples[last])
    }

    pub fn hard(&self, after_ms: u64) -> u64 {
        self.sample(after_ms).map_or(0, |s| s.hard)
    }

    /// What heavy counts a job to use: file pages the kernel calls active
    /// too. The record does not tell those apart, so a share of the file
    /// pages no process maps stands for them.
    pub fn used_by_heavys_count(&self, after_ms: u64, active_percent: u64) -> u64 {
        self.sample(after_ms)
            .map_or(0, |s| s.hard + s.mapped + s.cache * active_percent / 100)
    }

    pub fn held(&self, after_ms: u64) -> u64 {
        self.sample(after_ms).map_or(0, |s| s.hard + s.mapped)
    }
}

#[derive(Clone, Copy, Debug)]
struct Minute {
    t: u64,
    /// Available in WSL had no job held anything.
    wsl_without_jobs: f64,
    windows_available: Option<u64>,
    /// In the pool, belonging to no job.
    pool_other: f64,
    card_free_without_jobs: Option<u64>,
}

/// The machine without the jobs, minute by minute.
pub struct Machine {
    minutes: Vec<Minute>,
    pub wsl_total: u64,
    pub card_total: u64,
    pub clamped: usize,
}

impl Machine {
    fn around(&self, t: u64) -> (Minute, Minute, f64) {
        let next = self.minutes.partition_point(|m| m.t <= t);
        let after = self.minutes[next.min(self.minutes.len() - 1)];
        let before = self.minutes[next.saturating_sub(1)];
        let span = after.t.saturating_sub(before.t).max(1) as f64;
        (
            before,
            after,
            (t.saturating_sub(before.t) as f64 / span).min(1.0),
        )
    }

    pub fn wsl_without_jobs(&self, t: u64) -> u64 {
        let (a, b, part) = self.around(t);
        (a.wsl_without_jobs + (b.wsl_without_jobs - a.wsl_without_jobs) * part) as u64
    }

    pub fn pool_other(&self, t: u64) -> u64 {
        let (a, b, part) = self.around(t);
        (a.pool_other + (b.pool_other - a.pool_other) * part) as u64
    }

    pub fn windows_available(&self, t: u64) -> Option<u64> {
        self.around(t).0.windows_available
    }

    pub fn card_free_without_jobs(&self, t: u64) -> Option<u64> {
        self.around(t).0.card_free_without_jobs
    }

    pub fn minutes(&self) -> usize {
        self.minutes.len()
    }
}

pub struct Record {
    pub jobs: Vec<Job>,
    pub vanished: Vec<Job>,
    pub machine: Machine,
    /// What was left out or not understood, with how many.
    pub counts: BTreeMap<&'static str, usize>,
}

/// The lines of a file of the record that are not empty.
fn lines(path: &Path) -> Result<impl Iterator<Item = Vec<u8>>> {
    let file = File::open(path).with_context(|| path.display().to_string())?;
    let read: Box<dyn Read> = if path.extension().is_some_and(|e| e == "gz") {
        Box::new(MultiGzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let split = BufReader::with_capacity(1 << 20, read).split(b'\n');
    let path = path.to_owned();
    Ok(split
        .map(move |line| line.unwrap_or_else(|e| panic!("{}: {e}", path.display())))
        .filter(|line| !line.is_empty()))
}

fn days(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)?
        .map(|entry| Ok(entry?.path()))
        .collect::<Result<_>>()?;
    files.sort();
    Ok(files)
}

fn read(value: &Measured<u64>) -> u64 {
    value.value().copied().unwrap_or(0)
}

/// `/srv/ahjo-worktrees/x` and `/srv/ahjo/.claude/worktrees/x` are
/// `/srv/ahjo`.
fn project(folder: &str) -> String {
    if let Some((project, _)) = folder.split_once("/.claude/worktrees/") {
        return project.to_owned();
    }
    match folder.split_once("-worktrees/") {
        Some((project, _)) => project.to_owned(),
        None => folder.to_owned(),
    }
}

#[derive(Default)]
struct Claim {
    asked: Option<(u64, Asked)>,
    granted: Option<(u64, Option<String>)>,
    released: Option<u64>,
    refused: bool,
    last: u64,
}

struct Group {
    ended_at: u64,
    was_killed: bool,
    samples: Vec<GroupSample>,
}

pub fn load(folder: &Path, from: u64, until: u64) -> Result<Record> {
    let mut counts = BTreeMap::new();
    let mut claims: HashMap<String, Claim> = HashMap::new();
    for line in lines(&folder.join("claims.jsonl"))? {
        let Ok(line) = serde_json::from_slice::<ClaimLine>(&line) else {
            *counts.entry("claim lines not read").or_default() += 1;
            continue;
        };
        let claim = claims.entry(line.claim).or_default();
        claim.last = claim.last.max(line.at);
        match line.event {
            ClaimEvent::Asked(asked) => claim.asked = Some((line.at, *asked)),
            ClaimEvent::Granted { unit, .. } => claim.granted = Some((line.at, unit)),
            ClaimEvent::Released { .. } => claim.released = Some(line.at),
            ClaimEvent::Refused { .. } => claim.refused = true,
            ClaimEvent::Waited { .. } => {}
        }
    }
    claims.retain(|_, claim| {
        let asked = claim.asked.as_ref();
        asked.is_some_and(|(at, _)| (from..until).contains(at))
    });
    let groups = groups(folder, &claims, &mut counts)?;

    // The memory claim a graphics card claim holds inside it.
    let mut inside: HashMap<String, String> = HashMap::new();
    for (id, claim) in &claims {
        let (_, asked) = claim.asked.as_ref().unwrap();
        if let Some(outer) = asked.within.as_ref().filter(|w| claims.contains_key(*w)) {
            inside.insert(outer.clone(), id.clone());
        }
    }
    let (mut jobs, mut vanished) = (Vec::new(), Vec::new());
    for (id, claim) in &claims {
        let (_, asked) = claim.asked.as_ref().unwrap();
        let outer = outer(&claims, asked);
        if outer.is_some_and(|outer| outer.by == AskedOf::GpuLock) {
            continue; // part of its card job
        }
        if asked.by == AskedOf::Host || outer.is_some_and(|outer| outer.by == AskedOf::Host) {
            *counts
                .entry("jobs Host itself admitted, or inside one, left out")
                .or_default() += 1;
            continue;
        }
        let memory = match asked.by {
            AskedOf::Heavy | AskedOf::Host => Some(claim),
            AskedOf::GpuLock => inside.get(id).map(|inner| &claims[inner]),
        };
        match job(id, claim, memory, &groups) {
            Ok(job) if job.left_at.is_some() => vanished.push(job),
            Ok(job) => jobs.push(job),
            Err(why) => *counts.entry(why).or_default() += 1,
        }
    }
    jobs.sort_by_key(|job| (job.asked_at, job.claim.clone()));
    vanished.sort_by_key(|job| job.asked_at);
    let machine = machine(folder, from, until, &jobs, &mut counts)?;
    Ok(Record {
        jobs,
        vanished,
        machine,
        counts,
    })
}

/// The claim the asker ran in.
fn outer<'a>(claims: &'a HashMap<String, Claim>, asked: &Asked) -> Option<&'a Asked> {
    let outer = claims.get(asked.within.as_ref()?)?;
    outer.asked.as_ref().map(|(_, asked)| asked)
}

fn job(
    id: &str,
    claim: &Claim,
    memory: Option<&Claim>,
    groups: &HashMap<String, Group>,
) -> Result<Job, &'static str> {
    let (asked_at, asked) = claim.asked.as_ref().unwrap();
    if claim.refused || memory.is_some_and(|memory| memory.refused) {
        return Err("jobs refused or cancelled, left out");
    }
    let folder = asked.project_folder.value().map_or("none", |f| f.as_str());
    let program = asked.program.value().map_or("?", |p| p.as_str());
    let of_memory = memory.map(|m| m.asked.as_ref().unwrap());
    let mut job = Job {
        claim: id.to_owned(),
        kind: format!("{} {program}", project(folder)),
        asked_at: *asked_at,
        ran_ms: 0,
        declared: of_memory.map_or(0, |(_, asked)| asked.applied.wsl_memory.unwrap_or(0)),
        windows: of_memory.map_or(0, |(_, asked)| asked.applied.windows_memory.unwrap_or(0)),
        takes_slot: asked.how == AskedHow::Run,
        gives_up_after_ms: of_memory.and_then(|(_, asked)| match asked.settings {
            ahjo_host_contract::claims::Settings::Heavy {
                gives_up_after_ms, ..
            } => gives_up_after_ms,
            _ => None,
        }),
        card: asked.applied.gpu.map(|need| match need {
            GpuNeed::Whole => CardNeed::Whole,
            GpuNeed::Memory(memory) => CardNeed::Memory(memory),
        }),
        user_waits: asked.priority.unwrap_or(0) > 0,
        memory_after_ms: 0,
        samples: Vec::new(),
        memory_peak: 0,
        was_held_down: false,
        real_card_wait_ms: 0,
        real_memory_wait_ms: 0,
        left_at: None,
        stated: None,
    };
    let Some((granted_at, _)) = claim.granted else {
        job.left_at = Some(claim.last);
        return Ok(job);
    };
    let first_wait = granted_at.saturating_sub(*asked_at);
    let mut ended_at = claim.released;
    if asked.by == AskedOf::GpuLock {
        job.real_card_wait_ms = first_wait;
    } else {
        job.real_memory_wait_ms = first_wait;
    }
    if let Some(memory) = memory {
        let Some((memory_granted, unit)) = &memory.granted else {
            return Err("card jobs whose memory was never granted, left out");
        };
        if asked.by == AskedOf::GpuLock {
            let memory_asked = memory.asked.as_ref().unwrap().0;
            job.memory_after_ms = memory_asked.saturating_sub(granted_at);
            job.real_memory_wait_ms = memory_granted.saturating_sub(memory_asked);
        }
        let unit = unit.as_ref().ok_or("slots without a scope, left out")?;
        let group = groups.get(unit).ok_or("jobs with no group, left out")?;
        ended_at = ended_at.or(Some(group.ended_at));
        for sample in &group.samples {
            job.samples.push(Sample {
                after_ms: sample.t.saturating_sub(*memory_granted),
                hard: read(&sample.anon) + read(&sample.shmem) + read(&sample.kernel),
                swap: read(&sample.swap),
                mapped: read(&sample.file_mapped),
                cache: read(&sample.file)
                    .saturating_sub(read(&sample.shmem) + read(&sample.file_mapped)),
            });
            job.memory_peak = job.memory_peak.max(read(&sample.memory_peak));
            job.was_held_down |= read(&sample.ceiling_hits) > 0;
        }
        job.was_held_down |= group.was_killed;
    }
    let ended_at = ended_at.ok_or("jobs whose end is not known, left out")?;
    let in_claim = ended_at.saturating_sub(granted_at);
    job.ran_ms = if asked.by == AskedOf::GpuLock {
        in_claim.saturating_sub(job.real_memory_wait_ms)
    } else {
        in_claim
    };
    Ok(job)
}

/// The groups the claims' scopes became, by unit, with their samples.
fn groups(
    folder: &Path,
    claims: &HashMap<String, Claim>,
    counts: &mut BTreeMap<&'static str, usize>,
) -> Result<HashMap<String, Group>> {
    let units: std::collections::HashSet<&str> = claims
        .values()
        .filter_map(|claim| claim.granted.as_ref()?.1.as_deref())
        .collect();
    let mut unit_of: HashMap<String, String> = HashMap::new();
    let mut found: HashMap<String, Group> = HashMap::new();
    for line in lines(&folder.join("groups.jsonl"))? {
        match serde_json::from_slice(&line) {
            Ok(GroupEvent::Appeared(group)) if units.contains(group.unit.as_str()) => {
                unit_of.insert(group.group, group.unit);
            }
            Ok(GroupEvent::Ended(end)) => {
                if let Some(unit) = unit_of.get(&end.group) {
                    let ending = end.ending.value();
                    let was_killed = ending
                        .is_some_and(|e| e.kernel_oom_kills > 0 || e.oomd_killed.unwrap_or(0) > 0);
                    let group = Group {
                        ended_at: end.at.unwrap_or(end.noticed_at),
                        was_killed,
                        samples: Vec::new(),
                    };
                    found.insert(unit.clone(), group);
                }
            }
            Ok(_) => {}
            Err(_) => *counts.entry("group lines not read").or_default() += 1,
        }
    }
    let days = days(&folder.join("series"))?;
    let of_day = |path: &PathBuf| -> Result<(Vec<GroupSample>, usize)> {
        let (mut samples, mut unread) = (Vec::new(), 0);
        for line in lines(path)? {
            match serde_json::from_slice::<GroupSample>(&line) {
                Ok(sample) if unit_of.contains_key(&sample.group) => samples.push(sample),
                Ok(_) => {}
                Err(_) => unread += 1,
            }
        }
        Ok((samples, unread))
    };
    let read: Vec<Result<(Vec<GroupSample>, usize)>> = std::thread::scope(|threads| {
        let of_day = &of_day;
        let running: Vec<_> = days
            .iter()
            .map(|day| threads.spawn(move || of_day(day)))
            .collect();
        running.into_iter().map(|day| day.join().unwrap()).collect()
    });
    for day in read {
        let (samples, unread) = day?;
        *counts.entry("sample lines not read").or_default() += unread;
        for sample in samples {
            if let Some(group) = found.get_mut(&unit_of[&sample.group]) {
                group.samples.push(sample);
            }
        }
    }
    for group in found.values_mut() {
        group.samples.sort_by_key(|sample| sample.t);
    }
    Ok(found)
}

fn machine(
    folder: &Path,
    from: u64,
    until: u64,
    jobs: &[Job],
    counts: &mut BTreeMap<&'static str, usize>,
) -> Result<Machine> {
    const HOUR: u64 = 3_600_000;
    let mut minutes = Vec::new();
    let (mut wsl_total, mut card_total, mut clamped) = (0, 0, 0);
    let mut card_free = None;
    for day in days(&folder.join("machine"))? {
        for line in lines(&day)? {
            let Ok(line) = serde_json::from_slice::<MachineSample>(&line) else {
                *counts.entry("machine lines not read").or_default() += 1;
                continue;
            };
            if line.t + HOUR < from || line.t > until + 6 * HOUR {
                continue;
            }
            let Some(wsl) = line.wsl.value() else {
                *counts.entry("minutes without WSL's memory").or_default() += 1;
                continue;
            };
            wsl_total = wsl.total;
            let live = jobs
                .iter()
                .filter(|job| (job.real_start()..job.real_start() + job.ran_ms).contains(&line.t));
            let (mut hard, mut card_used) = (0, false);
            for job in live {
                hard += job.hard(line.t - job.real_start());
                card_used |= job.card.is_some();
            }
            let slice = line
                .slices
                .iter()
                .find(|(path, _)| path.ends_with(HEAVY_SLICE))
                .and_then(|(_, slice)| slice.value());
            let in_pool = slice.map_or(0, |s| read(&s.current).saturating_sub(read(&s.file)));
            clamped += usize::from(in_pool < hard);
            if let Some(card) = line.gpu.value().and_then(|cards| cards.first()) {
                card_total = card.total.unwrap_or(card_total);
                // While a job uses the card, what others use of it is
                // taken to be what they used before.
                if let (false, Some(used)) = (card_used, card.used) {
                    card_free = Some(card_total.saturating_sub(used));
                }
            }
            minutes.push(Minute {
                t: line.t,
                wsl_without_jobs: ((wsl.available + hard).min(wsl.total)) as f64,
                windows_available: line.windows.value().map(|w| w.available),
                pool_other: in_pool.saturating_sub(hard) as f64,
                card_free_without_jobs: card_free,
            });
        }
    }
    minutes.sort_by_key(|minute| minute.t);
    anyhow::ensure!(!minutes.is_empty(), "no machine lines in the span");
    Ok(Machine {
        minutes,
        wsl_total,
        card_total,
        clamped,
    })
}
