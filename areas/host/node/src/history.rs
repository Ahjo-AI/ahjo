//! `heavy_list`: past jobs one by one, from Host's records. The claims
//! say who asked, the wait and the answer; the meter's groups say when a
//! job ran and how it ended; its attribution names the session, and its
//! samples what it held, as its starter does for a job of Host's.
//!
//! The claims, groups and attribution are read from the span's start on,
//! found by halving. The samples are far larger, so only the days the
//! listed jobs ran in are read, and only their own lines are parsed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_host_contract::claims::{
    Asked, AskedOf, ClaimEvent, ClaimLine, JobMeasured, Refusal, WaitReason,
};
use ahjo_host_contract::heavy::HeavyEnd;
use ahjo_host_contract::history::{HeavyList, HeavyListed, JobOutcome, PastJob};
use ahjo_host_contract::record::{
    GroupAttribution, GroupEnded, GroupEvent, GroupSample, Measured, SessionRef,
};
use ahjo_host_contract::{BAD_REQUEST, UNAVAILABLE};

use crate::heavy::{Tail, end_of, text_of, unread_claims};
use crate::meter::hours::{self, Privacy, PrivateList};

const DAY_MS: u64 = 24 * hours::HOUR_MS;
const MOST_DAYS: u32 = 31;
const LIMIT: u32 = 50;
const MOST: u32 = 500;
/// Lines of claims that ran at once can be a little out of order.
const MARGIN: u64 = 60_000;

/// A claim's life, as its lines tell it.
struct Claim {
    at: u64,
    asked: Asked,
    waited_for: Vec<WaitReason>,
    /// When it was answered, and what: the scope it was given, if any.
    answer: Option<(u64, Result<Option<String>, Refusal>)>,
    /// gpu-lock's or Host's end.
    released: Option<Released>,
}

#[derive(Clone, Copy)]
struct Released {
    at: u64,
    exit: Option<i32>,
    /// What Host's starter saw of the job, where it saw it end.
    measured: Option<JobMeasured>,
}

/// A job's scope, as the meter saw it.
struct Scope {
    group: String,
    at: u64,
    ended: Option<GroupEnded>,
    /// A later start of the meter did not find it.
    gone: bool,
    /// What its attribution says of its project folder and session.
    folder: Option<String>,
    session: Option<SessionRef>,
}

/// The most of each figure over a group's samples.
#[derive(Default)]
struct Most {
    sampled: bool,
    /// A day it ran in was not read to its end.
    unread: bool,
    held: Option<u64>,
    touched: Option<u64>,
    cpu: Option<u64>,
}

/// The answer at `now`. It reads files and blocks: call it off the async
/// threads.
pub fn show(
    records: Option<&Path>,
    private: &PrivateList,
    args: HeavyList,
    node: String,
    now: u64,
) -> Result<HeavyListed, Error> {
    let Some(dir) = records else {
        return Err(Error::new(
            UNAVAILABLE,
            "This node keeps no records: set [host] records to a folder for its meter",
        ));
    };
    let days = args.days.unwrap_or(1);
    if !(1..=MOST_DAYS).contains(&days) {
        return Err(Error::new(
            BAD_REQUEST,
            format!("--days {days} is not from 1 to {MOST_DAYS}"),
        ));
    }
    let limit = args.limit.unwrap_or(LIMIT);
    if !(1..=MOST).contains(&limit) {
        return Err(Error::new(
            BAD_REQUEST,
            format!("--limit {limit} is not from 1 to {MOST}"),
        ));
    }
    let from = now.saturating_sub(u64::from(days) * DAY_MS);
    let mut not_read = Vec::new();
    let mut tell = |file: &str, error: std::io::Error| not_read.push(format!("{file}: {error}"));

    let (claims, began, unread) = claims(&dir.join("claims.jsonl"), from).unwrap_or_else(|error| {
        tell("claims.jsonl", error);
        Default::default()
    });
    let unread = unread_claims(unread);
    let units = claims
        .values()
        .filter_map(|claim| claim.unit().map(str::to_owned))
        .collect();
    let mut scopes = scopes(&dir.join("groups.jsonl"), from, &units).unwrap_or_else(|error| {
        tell("groups.jsonl", error);
        HashMap::new()
    });
    // Without it no job can be told not to have run in a private folder.
    let attributed = attribute(&dir.join("attribution.jsonl"), from, &mut scopes)
        .map_err(|error| tell("attribution.jsonl", error))
        .is_ok();

    // A gpu-lock claim names no scope: its job runs through a heavy job of
    // its own, whose scope is the one it is measured and named by.
    let mut inner: HashMap<&str, Vec<&Scope>> = HashMap::new();
    for claim in claims.values() {
        if let (Some(outer), Some(unit)) = (&claim.asked.within, claim.unit())
            && let Some(scope) = scopes.get(unit)
        {
            inner.entry(outer).or_default().push(scope);
        }
    }
    let own: HashMap<&str, Vec<&Scope>> = scopes
        .iter()
        .map(|(unit, scope)| (unit.as_str(), vec![scope]))
        .collect();
    let ran_in = |id: &str, claim: &Claim| -> &[&Scope] {
        let own = claim.unit().and_then(|unit| own.get(unit));
        own.or_else(|| inner.get(id)).map_or(&[], Vec::as_slice)
    };
    let privacy = Privacy::read(private);
    // Each job that may be named, and its folder. The claim's folder is
    // the asker's word; the attribution's is read with the private list.
    let named: HashMap<&str, &str> = claims
        .iter()
        .filter(|_| attributed)
        .filter_map(|(id, claim)| {
            let folder = claim.asked.project_folder.value()?;
            let mut seen = ran_in(id, claim).iter().filter_map(|s| s.folder.as_deref());
            (privacy.may_name(folder) && seen.all(|seen| privacy.may_name(seen)))
                .then_some((id.as_str(), folder.as_str()))
        })
        .collect();
    let sessions = Sessions::of(claims.iter().map(|(id, claim)| (claim, ran_in(id, claim))));
    let mut jobs: Vec<(PastJob, Option<&Scope>, Option<JobMeasured>)> = claims
        .iter()
        .filter(|(_, claim)| from <= claim.at && claim.at <= now)
        .map(|(id, claim)| {
            let ran_in = ran_in(id, claim);
            let mut job = job(id, claim, ran_in);
            // Figures of several scopes would not add up to one job's.
            let scope = match ran_in {
                [only] => Some(*only),
                _ => None,
            };
            if let Some(folder) = named.get(id.as_str()) {
                name(&mut job, folder, claim, ran_in, &sessions, &privacy);
                job.within =
                    (claim.asked.within.clone()).filter(|outer| named.contains_key(outer.as_str()));
            }
            let measured = claim.released.and_then(|released| released.measured);
            (job, scope, measured)
        })
        .filter(|(job, ..)| {
            let project = args.project.as_deref();
            let session = args.session.as_deref();
            project.is_none_or(|p| job.project.as_deref() == Some(p))
                && session.is_none_or(|s| {
                    job.session.as_deref() == Some(s) || job.harness_session.as_deref() == Some(s)
                })
        })
        .collect();
    jobs.sort_by(|(a, ..), (b, ..)| (b.asked_at, &b.claim).cmp(&(a.asked_at, &a.claim)));
    let left_out = jobs.len().saturating_sub(limit as usize) as u32;
    jobs.truncate(limit as usize);

    let most = samples(
        dir,
        now,
        jobs.iter().filter_map(|(_, scope, _)| *scope),
        &mut tell,
    );
    let jobs = jobs
        .into_iter()
        .map(|(mut job, scope, measured)| {
            if let Some(scope) = scope {
                measure(&mut job, scope, most.get(&scope.group));
            }
            // Its starter read it too, while no meter ran as well. Neither
            // saw more than there was, so the larger is nearer.
            if let Some(measured) = measured {
                for (told, seen) in [
                    (&mut job.held_at_least, measured.held),
                    (&mut job.touched, measured.touched),
                ] {
                    if let Some(most) = told.value().copied().max(seen) {
                        *told = Measured::Value(most);
                    }
                }
            }
            job
        })
        .collect();
    Ok(HeavyListed {
        node,
        from,
        until: now,
        jobs,
        left_out,
        recorded_from: began.filter(|at| *at > from),
        unnamed: match (privacy.unread(), attributed) {
            (Some(why), _) => Some(format!(
                "No job is named: the list of private workspaces could not be read ({why})"
            )),
            (None, false) => Some(
                "No job is named: which folders jobs ran in could not be read \
                 (attribution.jsonl)"
                    .into(),
            ),
            (None, true) => None,
        },
        not_read: not_read.into_iter().chain(unread).collect(),
    })
}

impl Claim {
    /// The harness's own id of the session that asked.
    fn session_id(&self) -> Option<&str> {
        self.asked.session.value()?.key.as_deref()
    }

    fn unit(&self) -> Option<&str> {
        match &self.answer {
            Some((_, Ok(unit))) => unit.as_deref(),
            _ => None,
        }
    }
}

/// The claims asked at or after about `from`, when the file begins, and how
/// many lines could not be read.
type Claims = (HashMap<String, Claim>, Option<u64>, usize);

fn claims(file: &Path, from: u64) -> std::io::Result<Claims> {
    let mut tail = Tail::default();
    let (_, lines) = tail.read(file, from.saturating_sub(MARGIN), |line| !line.is_empty())?;
    let mut unread = 0;
    let mut claims: HashMap<String, Claim> = HashMap::new();
    let mut later = Vec::new();
    for line in lines {
        let Ok(line) = serde_json::from_str::<ClaimLine>(&line) else {
            unread += 1;
            continue;
        };
        match line.event {
            ClaimEvent::Asked(asked) => {
                claims.entry(line.claim).or_insert(Claim {
                    at: line.at,
                    asked: *asked,
                    waited_for: vec![],
                    answer: None,
                    released: None,
                });
            }
            event => later.push((line.claim, line.at, event)),
        }
    }
    // After every asking, since lines written at once can change places.
    later.sort_by_key(|(_, at, _)| *at);
    for (id, at, event) in later {
        let Some(claim) = claims.get_mut(&id) else {
            continue;
        };
        match event {
            // Host can write a line twice, and waits for one reason both
            // on its own account and behind another.
            ClaimEvent::Waited { reason, .. } if claim.waited_for.contains(&reason) => {}
            ClaimEvent::Waited { reason, .. } => claim.waited_for.push(reason),
            ClaimEvent::Granted { unit, .. } => claim.answer = Some((at, Ok(unit))),
            ClaimEvent::Refused { why, .. } => claim.answer = Some((at, Err(why))),
            ClaimEvent::Released { exit, measured, .. } => {
                claim.released = Some(Released { at, exit, measured });
            }
            ClaimEvent::Changed { to, .. } => {
                claim.asked.applied.wsl_memory = Some(to.wsl_memory);
                claim.asked.applied.gpu = to.gpu;
            }
            ClaimEvent::Asked(_) => {}
        }
    }
    Ok((claims, tail.began(), unread))
}

/// The scopes named in `units`, by unit.
fn scopes(
    file: &Path,
    from: u64,
    units: &HashSet<String>,
) -> std::io::Result<HashMap<String, Scope>> {
    let mut groups: HashSet<String> = HashSet::new();
    let (_, lines) = Tail::default().read(file, from.saturating_sub(MARGIN), |line| {
        if line.contains("\"event\":\"started\"") {
            return true;
        }
        let Some(group) = text_of(line, "group") else {
            return false;
        };
        if text_of(line, "unit").is_some_and(|unit| units.contains(unit)) {
            groups.insert(group.to_owned());
        }
        groups.contains(group)
    })?;
    let mut scopes: HashMap<String, Scope> = HashMap::new();
    let mut unit_of: HashMap<String, String> = HashMap::new();
    for line in lines {
        match serde_json::from_str::<GroupEvent>(&line) {
            Ok(GroupEvent::Appeared(a)) => {
                unit_of.insert(a.group.clone(), a.unit.clone());
                scopes.insert(
                    a.unit,
                    Scope {
                        group: a.group,
                        at: a.at,
                        ended: None,
                        gone: false,
                        folder: None,
                        session: None,
                    },
                );
            }
            Ok(GroupEvent::Ended(e)) => {
                if let Some(scope) = unit_of.get(&e.group).and_then(|u| scopes.get_mut(u)) {
                    scope.ended = Some(e);
                }
            }
            Ok(GroupEvent::Started(s)) => {
                let on: HashSet<&str> = s.continuing.iter().map(|g| g.group.as_str()).collect();
                for scope in scopes.values_mut() {
                    scope.gone |= !on.contains(scope.group.as_str());
                }
            }
            Err(_) => {}
        }
    }
    Ok(scopes)
}

/// Puts on each scope the folder and session its attribution names.
fn attribute(file: &Path, from: u64, scopes: &mut HashMap<String, Scope>) -> std::io::Result<()> {
    let by_group: HashMap<String, String> = scopes
        .iter()
        .map(|(unit, scope)| (scope.group.clone(), unit.clone()))
        .collect();
    let (_, lines) = Tail::default().read(file, from.saturating_sub(MARGIN), |line| {
        text_of(line, "group").is_some_and(|group| by_group.contains_key(group))
    })?;
    for line in lines {
        if let Ok(a) = serde_json::from_str::<GroupAttribution>(&line)
            && let Some(scope) = by_group.get(&a.group).and_then(|u| scopes.get_mut(u))
        {
            scope.folder = a.project_folder.value().cloned();
            scope.session = a.session.value().cloned();
        }
    }
    Ok(())
}

/// What the claim and the scopes it ran in tell of a job, with nothing
/// that names it.
fn job(id: &str, claim: &Claim, ran_in: &[&Scope]) -> PastJob {
    let asked = &claim.asked;
    let scope = claim.unit().and_then(|_| ran_in.first().copied());
    let measured = claim.released.and_then(|released| released.measured);
    let runs = |scope: &&Scope| scope.ended.is_none() && !scope.gone;
    let (outcome, refused, ended_at) = match (claim.released, &claim.answer, scope) {
        (Some(Released { at, exit, measured }), ..) => {
            let was_killed = measured.is_some_and(|measured| measured.killed_for_memory);
            let outcome = match exit {
                Some(0) => JobOutcome::Done,
                Some(_) if was_killed => JobOutcome::StoppedForMemory,
                Some(_) => JobOutcome::Failed,
                None => JobOutcome::NoEnd,
            };
            (outcome, None, Some(at))
        }
        (None, None, _) => (JobOutcome::NoAnswer, None, None),
        (None, Some((_, Err(why))), _) => (JobOutcome::Refused, Some(*why), None),
        (None, Some(_), Some(scope)) => match &scope.ended {
            Some(end) => {
                let outcome = match end.ending.value().map(end_of) {
                    Some(HeavyEnd::Done) => JobOutcome::Ended,
                    Some(HeavyEnd::Failed) => JobOutcome::Failed,
                    Some(HeavyEnd::StoppedForMemory) => JobOutcome::StoppedForMemory,
                    Some(HeavyEnd::NotRead) | None => JobOutcome::NoEnd,
                };
                (outcome, None, end.at)
            }
            None if scope.gone => (JobOutcome::NoEnd, None, None),
            None => (JobOutcome::Running, None, None),
        },
        (None, Some(_), None) if ran_in.iter().any(runs) => (JobOutcome::Running, None, None),
        (None, Some(_), None) => (JobOutcome::NoEnd, None, None),
    };
    let unmeasured = match (&claim.answer, asked.by) {
        _ if ran_in.len() > 1 => "it ran through several heavy jobs, each listed with its own",
        (Some((_, Ok(_))), AskedOf::GpuLock) => "the meter saw no heavy job it ran through",
        (Some((_, Ok(_))), AskedOf::Heavy | AskedOf::Host) => "the meter saw no scope of it",
        _ => "no start of it is recorded",
    };
    PastJob {
        claim: id.to_owned(),
        asked_of: asked.by,
        how: asked.how,
        project: None,
        withheld: true,
        program: None,
        session: None,
        harness: None,
        harness_session: None,
        within: None,
        asked_at: claim.at,
        waited_ms: claim
            .answer
            .as_ref()
            .map(|(at, _)| at.saturating_sub(claim.at)),
        waited_for: claim.waited_for.clone(),
        started_at: match (&claim.answer, scope) {
            (_, Some(scope)) => Some(scope.at),
            (Some((at, Ok(None))), None) => Some(*at),
            // The meter was down, and the job's starter was there.
            (Some((at, Ok(_))), None) if measured.is_some() => Some(*at),
            _ => None,
        },
        ended_at,
        outcome,
        refused,
        exit: claim.released.and_then(|released| released.exit),
        declared_memory: asked.declared.wsl_memory.or(asked.declared.wsl_ceiling),
        reserved_memory: asked.applied.wsl_memory,
        reserved_windows_memory: asked.applied.windows_memory.filter(|bytes| *bytes > 0),
        gpu: asked.applied.gpu,
        held_at_least: Measured::not(unmeasured),
        touched: Measured::not(unmeasured),
        cpu_usec: Measured::not(unmeasured),
    }
}

/// The names each harness's own session id went by in the span, and when,
/// from the jobs the meter saw: a job that was refused or never read is
/// named by another of its session's.
struct Sessions<'a>(HashMap<&'a str, Vec<(u64, &'a str)>>);

impl<'a> Sessions<'a> {
    fn of(claims: impl Iterator<Item = (&'a Claim, &'a [&'a Scope])>) -> Sessions<'a> {
        let mut names: HashMap<&str, Vec<(u64, &str)>> = HashMap::new();
        for (claim, ran_in) in claims {
            let Some(key) = claim.session_id() else {
                continue;
            };
            let seen = ran_in.iter().filter_map(|scope| scope.session.as_ref());
            let seen = seen.map(|session| (claim.at, session.name.as_str()));
            names.entry(key).or_default().extend(seen);
        }
        Sessions(names)
    }

    fn names(&self, claim: &Claim) -> &[(u64, &'a str)] {
        let names = claim.session_id().and_then(|key| self.0.get(key));
        names.map_or(&[], Vec::as_slice)
    }
}

/// Names a job that may be named, by its folder, program and session.
fn name(
    job: &mut PastJob,
    folder: &str,
    claim: &Claim,
    ran_in: &[&Scope],
    sessions: &Sessions,
    privacy: &Privacy,
) {
    job.withheld = false;
    job.project = Path::new(folder)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    job.program = claim.asked.program.value().cloned();
    let seen: Vec<&str> = ran_in
        .iter()
        .filter_map(|scope| Some(scope.session.as_ref()?.name.as_str()))
        .collect();
    let known = sessions.names(claim);
    // An id tells the session as its name does, so one private name it
    // went by keeps both back.
    let mut every = seen.iter().chain(known.iter().map(|(_, name)| name));
    if every.any(|name| privacy.in_session_name(name)) {
        return;
    }
    let nearest = known.iter().min_by_key(|(at, _)| at.abs_diff(claim.at));
    job.session = (seen.first().copied())
        .or(nearest.map(|(_, name)| *name))
        .map(str::to_owned);
    if let Some(session) = claim.asked.session.value() {
        job.harness = session.harness.clone();
        job.harness_session = session.key.clone();
    }
}

/// The most of each figure the samples of `scopes` show, by group.
fn samples<'a>(
    dir: &Path,
    now: u64,
    scopes: impl Iterator<Item = &'a Scope>,
    tell: &mut impl FnMut(&str, std::io::Error),
) -> HashMap<String, Most> {
    let mut most: HashMap<String, Most> = HashMap::new();
    let mut days: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for scope in scopes {
        most.insert(scope.group.clone(), Most::default());
        let end = match &scope.ended {
            Some(end) => end.last_sample_at.unwrap_or(end.noticed_at),
            None => now,
        };
        let end = end.max(scope.at);
        let starts = (scope.at / DAY_MS..=end / DAY_MS).map(|day| day * DAY_MS);
        for start in starts {
            let ran = days.entry(hours::day(start)).or_default();
            ran.push(scope.group.clone());
        }
    }
    for (day, ran) in days {
        let name = PathBuf::from("series").join(format!("{day}.jsonl"));
        let read = hours::each_line(&dir.join(&name), |line| {
            let Some(most) = text_of(line, "group").and_then(|group| most.get_mut(group)) else {
                return;
            };
            let Ok(sample) = serde_json::from_str::<GroupSample>(line) else {
                return;
            };
            most.add(&sample);
        });
        let error = match read {
            Ok(true) => continue,
            Ok(false) => std::io::Error::other("not there, or it breaks off"),
            Err(error) => error,
        };
        tell(&name.to_string_lossy(), error);
        for group in ran {
            most.entry(group).or_default().unread = true;
        }
    }
    most
}

impl Most {
    fn add(&mut self, s: &GroupSample) {
        self.sampled = true;
        self.held = self.held.max(s.held()).max(s.held_peak);
        self.touched = self.touched.max(s.memory_peak.value().copied());
        self.cpu = self.cpu.max(s.cpu_usec.value().copied());
    }
}

/// Puts on a job what its scope's samples and its ending measured.
fn measure(job: &mut PastJob, scope: &Scope, most: Option<&Most>) {
    let ending = scope.ended.as_ref().and_then(|end| end.ending.value());
    let why = match most {
        Some(most) if most.unread => "a day of its samples could not be read",
        Some(most) if most.sampled => "its samples do not hold it",
        _ if scope.ended.is_some() || scope.gone => "it ended before it was sampled",
        _ => "it has not been sampled yet",
    };
    let measured = |value: Option<u64>| value.map_or_else(|| Measured::not(why), Measured::Value);
    let held = most.and_then(|m| m.held);
    job.held_at_least = measured(held.max(scope.ended.as_ref().and_then(|end| end.held_peak)));
    let touched = most.and_then(|m| m.touched);
    job.touched = measured(touched.max(ending.and_then(|e| e.memory_peak)));
    let cpu = most.and_then(|m| m.cpu);
    job.cpu_usec = measured(cpu.max(ending.and_then(|e| e.cpu_usec)));
}
