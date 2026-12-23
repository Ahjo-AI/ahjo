//! What each kind's ended jobs held, from the whole record: heavy's jobs and
//! Host's, those whose starter was killed too.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use ahjo_host_contract::claims::{AskedOf, ClaimEvent, ClaimLine, EndedBy, JobMeasured};
use ahjo_host_contract::record::{GroupEvent, GroupSample};

use super::Peak;
use super::needs::{Kinds, kind_of};
use super::starter::sum;
use crate::heavy::text_of;
use crate::meter::hours;

const DAY_MS: u64 = 24 * hours::HOUR_MS;

struct Asked {
    kind: (String, String),
    ceiling: Option<u64>,
    is_hosts: bool,
    granted_at: u64,
    released: Option<Released>,
}

struct Released {
    at: u64,
    ended_by: Option<EndedBy>,
    measured: Option<JobMeasured>,
}

/// A job's group.
#[derive(Default)]
struct Ran {
    unit: String,
    at: u64,
    ended_at: Option<u64>,
    peak: Peak,
}

/// What the record tells of its jobs.
pub(super) struct Past {
    pub kinds: Kinds,
    /// Its files that are not there or could not be read to their end.
    pub not_read: Vec<String>,
    /// All of the jobs that ended were read, each from its group or from what
    /// its starter measured. A day without its samples takes only those along.
    pub has_all_jobs: bool,
}

/// The kinds in the record that `claims` (its `claims.jsonl`) is a part of.
pub(super) fn kinds(claims: &Path) -> Result<Past, String> {
    let dir = claims.parent().ok_or("the record has no folder")?;
    let name = |path: &Path| path.display().to_string();
    let read = |path: &Path, take: &mut dyn FnMut(&str)| match hours::each_line(path, take) {
        Ok(true) => None,
        Ok(false) => Some(format!("{} is not there or breaks off", name(path))),
        Err(error) => Some(format!("{}: {error}", name(path))),
    };
    let mut not_read = Vec::new();

    let mut asked: HashMap<String, Asked> = HashMap::new();
    let mut granted: Vec<(String, String, u64)> = Vec::new();
    let mut released: HashMap<String, Released> = HashMap::new();
    not_read.extend(read(claims, &mut |line| {
        let Ok(line) = serde_json::from_str::<ClaimLine>(line) else {
            return;
        };
        match line.event {
            ClaimEvent::Asked(of) => {
                let Some(kind) = kind_of(&of.project_folder, &of.program) else {
                    return;
                };
                let ceiling = of.applied.wsl_ceiling.or(of.applied.wsl_memory);
                asked.entry(line.claim).or_insert(Asked {
                    kind,
                    ceiling,
                    is_hosts: of.by == AskedOf::Host,
                    granted_at: 0,
                    released: None,
                });
            }
            ClaimEvent::Granted {
                unit: Some(unit), ..
            } => granted.push((line.claim, unit, line.at)),
            ClaimEvent::Released {
                ended_by, measured, ..
            } => {
                released.entry(line.claim).or_insert(Released {
                    at: line.at,
                    ended_by,
                    measured,
                });
            }
            _ => {}
        }
    }));
    // Lines written at once can change places.
    let mut of_unit: HashMap<String, Asked> = HashMap::new();
    for (claim, unit, at) in granted {
        if let Some(mut asked) = asked.remove(&claim) {
            asked.granted_at = at;
            asked.released = released.remove(&claim);
            of_unit.insert(unit, asked);
        }
    }
    let has_all_claims = not_read.is_empty();

    let mut ran: HashMap<String, Ran> = HashMap::new();
    not_read.extend(read(&dir.join("groups.jsonl"), &mut |line| {
        match serde_json::from_str(line) {
            Ok(GroupEvent::Appeared(group)) if of_unit.contains_key(&group.unit) => {
                let new = Ran {
                    unit: group.unit,
                    at: group.at,
                    ended_at: None,
                    peak: Peak::default(),
                };
                ran.insert(group.group, new);
            }
            Ok(GroupEvent::Ended(end)) => {
                let Some(ran) = ran.get_mut(&end.group) else {
                    return;
                };
                // Of one that ended unseen the samples may lack much: the
                // shorter it seems, the more its kernel's peak is used.
                let last = end.at.or(end.last_sample_at);
                ran.ended_at = Some(last.unwrap_or(ran.at));
                ran.peak.held = ran.peak.held.max(end.held_peak);
                if let Some(ending) = end.ending.value() {
                    ran.peak.touched = ran.peak.touched.max(ending.memory_peak);
                    ran.peak.was_killed_for_memory |=
                        ending.kernel_oom_kills > 0 || ending.oomd_killed.unwrap_or(0) > 0;
                }
            }
            _ => {}
        }
    }));
    let has_all_groups = not_read.is_empty();
    ran.retain(|_, ran| ran.ended_at.is_some());

    let days: BTreeSet<u64> = ran
        .values()
        .flat_map(|ran| ran.at / DAY_MS..=ran.ended_at.unwrap_or(ran.at) / DAY_MS)
        .collect();
    for day in days {
        let file = dir.join(format!("series/{}.jsonl", hours::day(day * DAY_MS)));
        not_read.extend(read(&file, &mut |line| {
            let Some(ran) = text_of(line, "group").and_then(|group| ran.get_mut(group)) else {
                return;
            };
            if let Ok(sample) = serde_json::from_str(line) {
                ran.peak.add(&sample);
            }
        }));
    }

    let mut ran: HashMap<String, Ran> = ran
        .into_values()
        .map(|ran| (ran.unit.clone(), ran))
        .collect();

    let mut kinds = Kinds::new();
    let mut lacks_one = false;
    for (unit, asked) in of_unit {
        let released = asked.released.as_ref();
        let measured = released.and_then(|released| Some((released.at, released.measured?)));
        let ran = match (ran.remove(&unit), measured) {
            (Some(mut ran), measured) => {
                if let Some((_, measured)) = measured {
                    ran.peak.add_measured(&measured);
                }
                ran
            }
            (None, Some((ended_at, measured))) => {
                let mut ran = Ran {
                    at: asked.granted_at,
                    ended_at: Some(ended_at),
                    ..Ran::default()
                };
                ran.peak.add_measured(&measured);
                ran
            }
            (None, None) => {
                // One of Host's with no end runs still, and its starter adds
                // it. When one of heavy's ended only its group tells.
                let never_ended = match released {
                    Some(released) => released.ended_by == Some(EndedBy::NotStarted),
                    None => asked.is_hosts,
                };
                lacks_one |= !never_ended;
                continue;
            }
        };
        let lasted_ms = ran.ended_at.unwrap_or(ran.at).saturating_sub(ran.at);
        // Without a ceiling the most it touched is the most that is known.
        let ceiling = asked.ceiling.or(ran.peak.touched).unwrap_or(0);
        if let Some(ended) = ran.peak.ended(lasted_ms, ceiling) {
            let (project, program) = asked.kind;
            let programs = kinds.entry(project).or_default();
            programs.entry(program).or_default().add(&ended);
        }
    }
    Ok(Past {
        kinds,
        not_read,
        has_all_jobs: has_all_claims && (has_all_groups || !lacks_one),
    })
}

impl Peak {
    /// What the job's starter saw of it.
    fn add_measured(&mut self, measured: &JobMeasured) {
        self.held = self.held.max(measured.held);
        self.beside = self.beside.max(measured.swap_and_mapped);
        self.touched = self.touched.max(measured.touched);
        self.hit_ceiling |= measured.hit_ceiling;
        self.was_killed_for_memory |= measured.killed_for_memory;
    }

    fn add(&mut self, sample: &GroupSample) {
        self.held = self.held.max(sample.held()).max(sample.held_peak);
        let (swap, mapped) = (sample.swap.value(), sample.file_mapped.value());
        self.beside = self.beside.max(sum(swap.copied(), mapped.copied()));
        self.touched = self.touched.max(sample.memory_peak.value().copied());
        let has_been = |times: Option<&u64>| times.is_some_and(|times| *times > 0);
        self.hit_ceiling |= has_been(sample.ceiling_hits.value());
        self.was_killed_for_memory |= has_been(sample.oom_kills.value());
    }
}
