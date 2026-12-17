//! Heavy and GPU jobs that failed or were stopped for memory, from Host's
//! records ([`ahjo_host_contract::record`], [`ahjo_host_contract::claims`]):
//! a heavy job is a group under `heavyjobs.slice` whose end systemd read
//! as anything but success, or in which a process was killed for memory;
//! a GPU job is a gpu-lock claim released with a nonzero exit. A job under
//! a private workspace is told as one, never by its folder or program.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::Path;

use ahjo_host_contract::{
    claims::{AskedOf, ClaimEvent, ClaimLine},
    events::{EventSourceRead, MachineEvent, MachineEventKind, MachineEventSource},
    record::{GroupAttribution, GroupEnded, GroupEvent},
};

use super::{Read, Window};
use crate::meter::hours::{HEAVY_JOB, PRIVATE_JOB, PrivateList};

/// What a job is told by, and whether that hides it.
struct Named {
    name: String,
    program: Option<String>,
    owner: Option<String>,
    is_private: bool,
}

/// How a job of `kind` (`heavy`, `GPU`) named `name` is called at the
/// start of a sentence: `Heavy job ahjo`, `A heavy job in a private
/// workspace`, or `A heavy job` when nothing names it.
fn called(kind: &str, name: &str) -> String {
    let within = match kind {
        "Heavy" => "heavy",
        other => other,
    };
    match name {
        HEAVY_JOB => format!("A {within} job"),
        PRIVATE_JOB => format!("A {within} job in a private workspace"),
        _ => format!("{kind} job {name}"),
    }
}

/// Reads the jobs in `window` from the records in `dir`.
pub(super) fn read(dir: Option<&Path>, list: &PrivateList, window: Window) -> Read {
    let source = MachineEventSource::JobRecords;
    let Some(dir) = dir else {
        return Read::not_read(source, "this node keeps no records ([host] records)");
    };
    let privacy = crate::meter::hours::Privacy::read(list);
    let mut not_read = Vec::new();
    let mut events = Vec::new();
    match heavy(dir, &privacy, window) {
        Ok(found) => events.extend(found),
        Err(e) => not_read.push(format!("groups.jsonl: {e}")),
    }
    match gpu(dir, &privacy, window) {
        Ok(found) => events.extend(found),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => not_read.push(format!("claims.jsonl: {e}")),
    }
    Read {
        events,
        source: EventSourceRead {
            source,
            holds_from: window.short(first_at(&dir.join("groups.jsonl"))),
            not_read: (!not_read.is_empty()).then(|| not_read.join("; ")),
        },
    }
}

/// Each line of `file` that `keep` keeps, read one at a time: the
/// records are read whole only line by line, never into memory at once.
fn lines(file: &Path, mut keep: impl FnMut(&str) -> bool) -> std::io::Result<Vec<String>> {
    let mut out = Vec::new();
    for line in BufReader::new(std::fs::File::open(file)?).lines() {
        let Ok(line) = line else { continue };
        if keep(&line) {
            out.push(line);
        }
    }
    Ok(out)
}

/// When the records in `file` begin: its first line's `at`.
fn first_at(file: &Path) -> Option<u64> {
    let first = BufReader::new(std::fs::File::open(file).ok()?)
        .lines()
        .next()?
        .ok()?;
    serde_json::from_str::<serde_json::Value>(&first).ok()?["at"].as_u64()
}

fn named(
    privacy: &crate::meter::hours::Privacy,
    folder: Option<&str>,
    program: Option<&str>,
) -> Named {
    let name = privacy.job_name(folder, program);
    let is_private = name == PRIVATE_JOB || privacy.unread().is_some();
    let owner = (!is_private && folder.is_some() && name != HEAVY_JOB).then(|| name.clone());
    Named {
        program: (!is_private).then(|| program.map(str::to_owned)).flatten(),
        name,
        owner,
        is_private,
    }
}

/// The heavy jobs that failed or were stopped for memory.
fn heavy(
    dir: &Path,
    privacy: &crate::meter::hours::Privacy,
    window: Window,
) -> std::io::Result<Vec<MachineEvent>> {
    let mut units: HashMap<String, String> = HashMap::new();
    let mut ended: Vec<GroupEnded> = Vec::new();
    // Only a heavy job's appearing and a bad ending are parsed.
    for line in lines(&dir.join("groups.jsonl"), |l| {
        (l.contains("\"appeared\"") && l.contains("heavyjobs.slice"))
            || (l.contains("\"ended\"") && !l.contains("\"result\":\"success\""))
    })? {
        match serde_json::from_str::<GroupEvent>(&line) {
            Ok(GroupEvent::Appeared(a)) if a.path.split('/').any(|p| p == "heavyjobs.slice") => {
                units.insert(a.group, a.unit);
            }
            Ok(GroupEvent::Ended(e)) => ended.push(e),
            _ => {}
        }
    }
    let ended: Vec<(GroupEnded, String, u64)> = ended
        .into_iter()
        .filter_map(|e| {
            let unit = units.get(&e.group)?.clone();
            let at = e.at.unwrap_or(e.noticed_at);
            window.holds(at).then_some((e, unit, at))
        })
        .filter(|(e, _, _)| {
            e.ending.value().is_some_and(|end| {
                let for_memory = end.kernel_oom_kills > 0
                    || end.oomd_killed.is_some_and(|n| n > 0)
                    || end.result.as_deref() == Some("oom-kill");
                let failed = !end.stopped && end.result.as_deref().is_some_and(|r| r != "success");
                for_memory || failed
            })
        })
        .collect();
    let wanted: HashSet<&str> = ended.iter().map(|(e, _, _)| e.group.as_str()).collect();
    let mut who: HashMap<String, GroupAttribution> = HashMap::new();
    if !wanted.is_empty() {
        let attribution = lines(&dir.join("attribution.jsonl"), |_| true).unwrap_or_default();
        for line in attribution {
            if let Ok(a) = serde_json::from_str::<GroupAttribution>(&line)
                && wanted.contains(a.group.as_str())
            {
                who.insert(a.group.clone(), a);
            }
        }
    }
    Ok(ended
        .into_iter()
        .map(|(e, unit, at)| {
            let a = who.get(&e.group);
            let job = named(
                privacy,
                a.and_then(|a| a.project_folder.value()).map(String::as_str),
                a.and_then(|a| a.program.value()).map(String::as_str),
            );
            let end = e.ending.value().cloned().unwrap_or_default();
            let for_memory = end.kernel_oom_kills > 0
                || end.oomd_killed.is_some_and(|n| n > 0)
                || end.result.as_deref() == Some("oom-kill");
            let result = end.result.as_deref().unwrap_or("not read");
            let text = match for_memory {
                true => format!("{} was stopped for memory", called("Heavy", &job.name)),
                false => format!("{} failed: {result}", called("Heavy", &job.name)),
            };
            let detail = match job.is_private {
                true => format!(
                    "A heavy job in a private workspace (or one that could not be told) {}.",
                    if for_memory {
                        "was stopped for memory"
                    } else {
                        "failed"
                    }
                ),
                false => {
                    let program = job
                        .program
                        .as_deref()
                        .map(|p| format!(" running {p}"))
                        .unwrap_or_default();
                    let kills = match (end.kernel_oom_kills, end.oomd_killed) {
                        (0, None | Some(0)) => String::new(),
                        (kernel, oomd) => format!(
                            " The kernel's OOM killer killed {kernel} of its processes{}.",
                            oomd.filter(|n| *n > 0)
                                .map(|n| format!(" and systemd-oomd {n}"))
                                .unwrap_or_default()
                        ),
                    };
                    format!(
                        "{}{program} ({unit}) ended with systemd's result {result}.{kills}",
                        called("Heavy", &job.name)
                    )
                }
            };
            MachineEvent {
                id: format!("group:{}", e.group),
                source: MachineEventSource::JobRecords,
                at,
                kind: MachineEventKind::Job,
                unit: Some(unit),
                process: None,
                owner: job.owner,
                text,
                detail,
                is_private: job.is_private,
            }
        })
        .collect())
}

/// The GPU jobs gpu-lock released with a nonzero exit.
fn gpu(
    dir: &Path,
    privacy: &crate::meter::hours::Privacy,
    window: Window,
) -> std::io::Result<Vec<MachineEvent>> {
    let mut asked: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    let mut released: Vec<(String, u64, i32)> = Vec::new();
    for line in lines(&dir.join("claims.jsonl"), |l| {
        (l.contains("\"asked\"") && l.contains("\"gpu_lock\""))
            || (l.contains("\"released\"")
                && !l.contains("\"exit\":0")
                && !l.contains("\"exit\":null"))
    })? {
        let Ok(claim) = serde_json::from_str::<ClaimLine>(&line) else {
            continue;
        };
        match claim.event {
            ClaimEvent::Asked(a) if a.by == AskedOf::GpuLock => {
                asked.insert(
                    claim.claim,
                    (
                        a.project_folder.value().cloned(),
                        a.program.value().cloned(),
                    ),
                );
            }
            ClaimEvent::Released { exit: Some(exit) } if exit != 0 && window.holds(claim.at) => {
                released.push((claim.claim, claim.at, exit));
            }
            _ => {}
        }
    }
    Ok(released
        .into_iter()
        .map(|(claim, at, exit)| {
            let (folder, program) = asked.get(&claim).cloned().unwrap_or_default();
            let job = named(privacy, folder.as_deref(), program.as_deref());
            let signal = if exit > 128 {
                format!(" (signal {})", exit - 128)
            } else {
                String::new()
            };
            let detail = match job.is_private {
                true => format!(
                    "A GPU job in a private workspace (or one that could not be told) ended with exit {exit}{signal}."
                ),
                false => format!(
                    "{}{} ended with exit {exit}{signal}, as gpu-lock recorded it.",
                    called("GPU", &job.name),
                    job.program.as_deref().map(|p| format!(" running {p}")).unwrap_or_default()
                ),
            };
            MachineEvent {
                id: format!("claim:{claim}"),
                source: MachineEventSource::JobRecords,
                at,
                kind: MachineEventKind::Job,
                unit: None,
                process: None,
                owner: job.owner,
                text: format!("{} failed: exit {exit}", called("GPU", &job.name)),
                detail,
                is_private: job.is_private,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    const SLICE: &str = "user.slice/user-1000.slice/user@1000.service/heavyjobs.slice";

    fn appeared(group: &str, unit: &str, path: &str) -> String {
        json!({"event": "appeared", "v": 1, "group": group, "at": 1000, "path": path,
               "unit": unit, "uid": 1000, "cadence": "job", "found": "event"})
        .to_string()
    }

    fn ended(group: &str, at: u64, result: &str, stopped: bool, kills: u32) -> String {
        json!({"event": "ended", "v": 1, "group": group, "at": at, "noticed_at": at,
               "last_sample_at": null, "ending": {"result": result, "stopped": stopped,
               "kernel_oom_kills": kills, "oomd_killed": null, "oom_memcg": null,
               "cpu_usec": null, "memory_peak": null, "swap_peak": null}})
        .to_string()
    }

    fn attributed(group: &str, folder: &str, program: &str) -> String {
        json!({"v": 1, "group": group, "at": 1000, "pid": 7, "program": program,
               "user": {"uid": 1000, "name": "u"}, "project_folder": folder,
               "session": {"not_measured": "it runs outside tmux"}, "heavy": null, "gpu": null})
        .to_string()
    }

    /// Records in a folder of the test's own, with a private root in it.
    fn records(label: &str) -> (PathBuf, PrivateList, String) {
        let dir = std::env::temp_dir().join(format!("ahjo-events-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hideaway = dir.join("hideaway").display().to_string();
        let list = dir.join("private-workspaces.json");
        std::fs::write(&list, json!({"roots": [{"path": hideaway}]}).to_string()).unwrap();
        let groups = [
            json!({"event": "started", "v": 1, "at": 500, "node": "n", "build": "b",
                   "boot_id": "x", "gap_from": null, "continuing": []})
            .to_string(),
            appeared("g-oom", "heavy-a.scope", &format!("{SLICE}/heavy-a.scope")),
            appeared("g-fail", "heavy-b.scope", &format!("{SLICE}/heavy-b.scope")),
            appeared("g-ok", "heavy-c.scope", &format!("{SLICE}/heavy-c.scope")),
            appeared(
                "g-stopped",
                "heavy-d.scope",
                &format!("{SLICE}/heavy-d.scope"),
            ),
            appeared(
                "g-hidden",
                "heavy-e.scope",
                &format!("{SLICE}/heavy-e.scope"),
            ),
            appeared("g-service", "web.service", "user.slice/web.service"),
            ended("g-oom", 2000, "oom-kill", false, 1),
            ended("g-fail", 3000, "exit-code", false, 0),
            ended("g-ok", 4000, "success", false, 0),
            ended("g-stopped", 5000, "signal", true, 0),
            ended("g-hidden", 6000, "oom-kill", false, 2),
            // Not a heavy job's.
            ended("g-service", 7000, "exit-code", false, 0),
        ];
        std::fs::write(dir.join("groups.jsonl"), groups.join("\n") + "\n").unwrap();
        let who = [
            attributed("g-oom", "/srv/ahjo", "cargo"),
            attributed("g-fail", "/srv/korpi", "python3"),
            attributed("g-hidden", &format!("{hideaway}/book"), "secret-tool"),
        ];
        std::fs::write(dir.join("attribution.jsonl"), who.join("\n") + "\n").unwrap();
        let sample = include_str!("../../../contract/tests/claims-sample.jsonl");
        std::fs::write(dir.join("claims.jsonl"), sample).unwrap();
        let private = PrivateList { list, home: None };
        (dir, private, hideaway)
    }

    #[test]
    fn heavy_jobs_that_failed_or_ran_out_of_memory_are_told_once_each() {
        let (dir, private, hideaway) = records("heavy");
        let window = Window {
            from: 0,
            until: 1_900_000_000_000,
            now: 1_000_000,
        };
        let read = read(Some(&dir), &private, window);
        assert_eq!(read.source.not_read, None);
        assert_eq!(
            read.source.holds_from,
            Some(500),
            "the records begin with the meter"
        );
        let seen: Vec<_> = read
            .events
            .iter()
            .map(|e| {
                (
                    e.id.as_str(),
                    e.text.as_str(),
                    e.owner.as_deref(),
                    e.is_private,
                )
            })
            .collect();
        assert_eq!(
            &seen[..3],
            [
                (
                    "group:g-oom",
                    "Heavy job ahjo was stopped for memory",
                    Some("ahjo"),
                    false
                ),
                (
                    "group:g-fail",
                    "Heavy job korpi failed: exit-code",
                    Some("korpi"),
                    false
                ),
                (
                    "group:g-hidden",
                    "A heavy job in a private workspace was stopped for memory",
                    None,
                    true
                ),
            ]
        );
        let hidden = &read.events[2];
        assert!(!hidden.detail.contains("secret-tool") && !hidden.detail.contains(&hideaway));
        assert!(
            read.events[0].detail.contains("cargo"),
            "{}",
            read.events[0].detail
        );
        // The GPU jobs the sample's gpu-lock released with exit 3, one each.
        let gpu: Vec<_> = read.events[3..]
            .iter()
            .map(|e| (e.id.as_str(), e.text.as_str()))
            .collect();
        assert_eq!(
            gpu,
            [
                (
                    "claim:00000000000000000000000000000006",
                    "GPU job ahjo failed: exit 3"
                ),
                (
                    "claim:00000000000000000000000000000008",
                    "GPU job ahjo failed: exit 3"
                ),
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_the_private_list_no_job_is_named() {
        let (dir, mut private, _) = records("unlisted");
        private.list = dir.join("missing.json");
        let window = Window {
            from: 0,
            until: 1_900_000_000_000,
            now: 1_000_000,
        };
        let read = read(Some(&dir), &private, window);
        assert!(!read.events.is_empty());
        for e in &read.events {
            assert!(e.is_private && e.owner.is_none(), "{e:?}");
            assert!(
                !e.detail.contains("cargo") && !e.text.contains("ahjo"),
                "{e:?}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
