//! What each kind's ended jobs held, from the whole record: heavy's jobs and
//! Host's, those whose starter was killed too.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use ahjo_host_contract::claims::{ClaimEvent, ClaimLine};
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
    unit: Option<String>,
}

/// A job's group.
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
    /// All of the jobs were read. A day without its samples takes only those
    /// along.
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
    let mut granted: Vec<(String, String)> = Vec::new();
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
                    unit: None,
                });
            }
            ClaimEvent::Granted {
                unit: Some(unit), ..
            } => granted.push((line.claim, unit)),
            _ => {}
        }
    }));
    // Lines written at once can change places.
    for (claim, unit) in granted {
        if let Some(asked) = asked.get_mut(&claim) {
            asked.unit = Some(unit);
        }
    }
    let of_unit: HashMap<String, Asked> = asked
        .into_values()
        .filter_map(|asked| Some((asked.unit.clone()?, asked)))
        .collect();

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
    let has_all_jobs = not_read.is_empty();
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

    let mut kinds = Kinds::new();
    for ran in ran.into_values() {
        let Asked { kind, ceiling, .. } = &of_unit[&ran.unit];
        let lasted_ms = ran.ended_at.unwrap_or(ran.at).saturating_sub(ran.at);
        // Without a ceiling the most it touched is the most that is known.
        let ceiling = ceiling.or(ran.peak.touched).unwrap_or(0);
        if let Some(ended) = ran.peak.ended(lasted_ms, ceiling) {
            let programs = kinds.entry(kind.0.clone()).or_default();
            programs.entry(kind.1.clone()).or_default().add(&ended);
        }
    }
    Ok(Past {
        kinds,
        not_read,
        has_all_jobs,
    })
}

impl Peak {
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
