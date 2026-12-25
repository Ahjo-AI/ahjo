//! Heavy and GPU jobs that failed or were stopped for memory, from Host's
//! records ([`ahjo_host_contract::record`], [`ahjo_host_contract::claims`]):
//! a heavy job is a group in one of [`crate::meter::JOB_SLICES`] whose end
//! systemd read as anything but success, or in which a process was killed
//! for memory; a GPU job is a claim of gpu-lock's, or of Host's with the graphics card,
//! released with a nonzero exit. A job of Host's without the card that only
//! exits so is not told: a build with a red test is no event of the machine's.
//! A job under a private workspace is told as one, never by its folder or program.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::Path;

use ahjo_host_contract::{
    ProcessManager,
    claims::{ClaimEvent, ClaimLine, EndedBy},
    events::{EventSourceRead, MachineEvent, MachineEventKind, MachineEventSource},
    record::{GroupAppeared, GroupAttribution, GroupEnded, GroupEnding, GroupEvent},
};

use super::{Read, Window};
use crate::heavy::unread_claims;
use crate::meter::hours::{HEAVY_JOB, PRIVATE_JOB, PrivateList};
use crate::meter::{host_unit, is_job};

/// What a job is told by, and whether that hides it.
struct Named {
    name: String,
    program: Option<String>,
    owner: Option<String>,
    is_private: bool,
}

/// How a job of `kind` (`heavy`, `GPU`) named `name` is called at the
/// start of a sentence: `Heavy job ahjo`, `Private heavy job` (a private
/// workspace's), or `A heavy job` when nothing names it.
fn called(kind: &str, name: &str) -> String {
    let within = match kind {
        "Heavy" => "heavy",
        other => other,
    };
    match name {
        HEAVY_JOB => format!("A {within} job"),
        PRIVATE_JOB => format!("Private {within} job"),
        _ => format!("{kind} job {name}"),
    }
}

/// Reads the jobs in `window` from the records in `dir`. It reads files
/// line by line and blocks: call it off the async threads.
pub(super) fn read(dir: Option<&Path>, list: &PrivateList, window: Window) -> Read {
    let source = MachineEventSource::JobRecords;
    let Some(dir) = dir else {
        return Read::not_read(source, "this node keeps no records ([host] records)");
    };
    let privacy = crate::meter::hours::Privacy::read(list);
    let mut not_read = Vec::new();
    let mut events = Vec::new();
    let mut starts = Vec::new();
    let groups = dir.join("groups.jsonl");
    let mut told = HashSet::new();
    match heavy(dir, &privacy, window) {
        Ok(found) => {
            for (unit, event) in found {
                told.insert(unit);
                events.push(event);
            }
            starts.push(first_at(&groups));
        }
        Err(e) => not_read.push(format!("groups.jsonl: {e}")),
    }
    let claims = dir.join("claims.jsonl");
    match gpu(&claims, &privacy, window, &told) {
        Ok((found, unread)) => {
            events.extend(found);
            not_read.extend(unread_claims(unread));
            starts.push(first_at(&claims));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => not_read.push(format!("claims.jsonl: {e}")),
    }
    // The records hold all from the later of the files' starts.
    let began = match starts.iter().any(Option::is_none) {
        true => None,
        false => starts.into_iter().flatten().max(),
    };
    Read {
        events,
        source: EventSourceRead {
            source,
            holds_from: window.short(began),
            not_read: (!not_read.is_empty()).then(|| not_read.join("; ")),
        },
    }
}

/// Calls `each` with every line of `file`, one at a time.
fn each_line(file: &Path, mut each: impl FnMut(&str)) -> std::io::Result<()> {
    for line in BufReader::new(std::fs::File::open(file)?).split(b'\n') {
        each(&String::from_utf8_lossy(&line?));
    }
    Ok(())
}

/// A record line's own `at`, read without parsing the line: the records
/// are in time order, so most lines are passed over by it. A key's quotes
/// are never escaped, as every quote in a string value is, so `"at":` is
/// only ever the key; `None` when it is not a number.
fn at_of(line: &str) -> Option<u64> {
    let rest = &line[line.find("\"at\":")? + 5..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// A record line's string field `key`, read without parsing the line: for
/// ids, which hold no quote.
fn text_of<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pattern = format!("\"{key}\":\"");
    let rest = &line[line.find(&pattern)? + pattern.len()..];
    rest.split('"').next()
}

/// When the records in `file` begin: its first line's `at`.
fn first_at(file: &Path) -> Option<u64> {
    let first = BufReader::new(std::fs::File::open(file).ok()?)
        .lines()
        .next()?
        .ok()?;
    at_of(&first)
}

fn named(
    privacy: &crate::meter::hours::Privacy,
    folder: Option<&str>,
    program: Option<&str>,
) -> Named {
    let name = privacy.job_name(folder, program);
    let is_private = privacy.unread().is_some() || folder.is_some_and(|f| !privacy.may_name(f));
    let owner = (!is_private && folder.is_some() && name != HEAVY_JOB).then(|| name.clone());
    Named {
        program: (!is_private).then(|| program.map(str::to_owned)).flatten(),
        name,
        owner,
        is_private,
    }
}

/// Whether a job's ending was a stop for memory: the kernel's or
/// systemd-oomd's kill, or systemd's result.
fn for_memory(end: &GroupEnding) -> bool {
    end.kernel_oom_kills > 0
        || end.oomd_killed.is_some_and(|n| n > 0)
        || end.result.as_deref() == Some("oom-kill")
}

/// The heavy jobs that failed or were stopped for memory, each with its unit.
fn heavy(
    dir: &Path,
    privacy: &crate::meter::hours::Privacy,
    window: Window,
) -> std::io::Result<Vec<(String, MachineEvent)>> {
    let mut jobs: HashMap<String, GroupAppeared> = HashMap::new();
    let mut ended: Vec<GroupEnded> = Vec::new();
    // Only a heavy job's appearing and a bad ending in the window are
    // parsed.
    each_line(&dir.join("groups.jsonl"), |line| {
        if line.contains("\"appeared\"") && text_of(line, "path").is_some_and(is_job) {
            if let Ok(GroupEvent::Appeared(a)) = serde_json::from_str(line)
                && is_job(&a.path)
            {
                jobs.insert(a.group.clone(), a);
            }
        } else if line.contains("\"ended\"")
            && !line.contains("\"result\":\"success\"")
            && at_of(line).is_none_or(|at| window.holds(at))
            && let Ok(GroupEvent::Ended(e)) = serde_json::from_str(line)
        {
            ended.push(e);
        }
    })?;
    let ended: Vec<(GroupEnded, &GroupAppeared, u64)> = ended
        .into_iter()
        .filter_map(|e| {
            let job = jobs.get(&e.group)?;
            let at = e.at.unwrap_or(e.noticed_at);
            window.holds(at).then_some((e, job, at))
        })
        .filter(|(e, _, _)| {
            e.ending.value().is_some_and(|end| {
                let failed = !end.stopped && end.result.as_deref().is_some_and(|r| r != "success");
                for_memory(end) || failed
            })
        })
        .collect();
    let wanted: HashSet<&str> = ended.iter().map(|(e, _, _)| e.group.as_str()).collect();
    let mut who: HashMap<String, GroupAttribution> = HashMap::new();
    // A job is attributed after it appears: lines before the first of
    // them (a minute's leeway for the clock) are passed over.
    if let Some(first) = ended.iter().map(|(_, job, _)| job.at).min() {
        let first = first.saturating_sub(60_000);
        // A file not there only names no job.
        let _ = each_line(&dir.join("attribution.jsonl"), |line| {
            if at_of(line).is_none_or(|at| at >= first)
                && text_of(line, "group").is_some_and(|g| wanted.contains(g))
                && let Ok(a) = serde_json::from_str::<GroupAttribution>(line)
            {
                who.insert(a.group.clone(), a);
            }
        });
    }
    let own = crate::host::units::own_uid();
    Ok(ended
        .into_iter()
        .map(|(e, appeared, at)| {
            let a = who.get(&e.group);
            let job = named(
                privacy,
                a.and_then(|a| a.project_folder.value()).map(String::as_str),
                a.and_then(|a| a.program.value()).map(String::as_str),
            );
            let end = e.ending.value().cloned().unwrap_or_default();
            let for_memory = for_memory(&end);
            let result = end.result.as_deref().unwrap_or("not read");
            let unit = &appeared.unit;
            let text = match for_memory {
                true => format!("{} was stopped for memory", called("Heavy", &job.name)),
                // The result only where it says more than a failure;
                // the detail tells how it ended.
                false => match super::journal::telling(end.result.as_deref()) {
                    Some(word) => format!("{} failed: {word}", called("Heavy", &job.name)),
                    None => format!("{} failed", called("Heavy", &job.name)),
                },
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
            // A private job's scope is not named either: it is the only
            // tie between its event and the job's other records.
            let shown = !job.is_private;
            let event = MachineEvent {
                id: format!("group:{}", e.group),
                source: MachineEventSource::JobRecords,
                at,
                kind: MachineEventKind::Job,
                unit: shown.then(|| unit.clone()),
                manager: (shown && appeared.uid == Some(own)).then_some(ProcessManager::User),
                process: None,
                owner: job.owner,
                text,
                detail,
                is_private: job.is_private,
            };
            (unit.clone(), event)
        })
        .collect())
}

/// The GPU jobs released with a nonzero exit, from `claims`, but those of
/// Host's in a unit already `told`.
fn gpu(
    claims: &Path,
    privacy: &crate::meter::hours::Privacy,
    window: Window,
    told: &HashSet<String>,
) -> std::io::Result<(Vec<MachineEvent>, usize)> {
    // Each gpu-lock or Host claim's asked line, kept whole and parsed only when
    // its release is one to tell.
    let mut asked: HashMap<String, String> = HashMap::new();
    let mut released: Vec<(String, u64, i32, bool)> = Vec::new();
    let mut unread = 0;
    let mut last = 0;
    each_line(claims, |line| {
        last = at_of(line).unwrap_or(last);
        if !line.is_empty() && !line.ends_with('}') {
            unread += usize::from(window.holds(last));
        } else if line.contains("\"asked\"")
            && (line.contains("\"gpu_lock\"") || line.contains("\"host\""))
        {
            if let Some(claim) = text_of(line, "claim") {
                asked.insert(claim.to_owned(), line.to_owned());
            }
        } else if line.contains("\"released\"")
            && !line.contains("\"exit\":0")
            && !line.contains("\"exit\":null")
            && window.holds(last)
        {
            match serde_json::from_str::<ClaimLine>(line) {
                // Only Host says how a claim ended.
                Ok(ClaimLine {
                    event:
                        ClaimEvent::Released {
                            exit: Some(exit),
                            ended_by: ended_by @ (None | Some(EndedBy::Itself)),
                            ..
                        },
                    claim,
                    at,
                    ..
                }) if exit != 0 => {
                    released.push((claim, at, exit, ended_by.is_some()));
                }
                Ok(_) => {}
                Err(_) => unread += 1,
            }
        }
    })?;
    let asked_of = |claim: &str| match serde_json::from_str::<ClaimLine>(asked.get(claim)?) {
        Ok(ClaimLine {
            event: ClaimEvent::Asked(asked),
            ..
        }) => Some(asked),
        _ => None,
    };
    let events = released
        .into_iter()
        .filter_map(|(claim, at, exit, is_hosts)| {
            let asked = asked_of(&claim);
            let has_card = asked.as_ref().is_some_and(|a| a.declared.gpu.is_some());
            if is_hosts && (!has_card || told.contains(&host_unit(&claim))) {
                return None;
            }
            let job = named(
                privacy,
                asked.as_ref().and_then(|a| a.project_folder.value()).map(String::as_str),
                asked.as_ref().and_then(|a| a.program.value()).map(String::as_str),
            );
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
                    "{}{} ended with exit {exit}{signal}, as {} recorded it.",
                    called("GPU", &job.name),
                    job.program.as_deref().map(|p| format!(" running {p}")).unwrap_or_default(),
                    if is_hosts { "Host" } else { "gpu-lock" }
                ),
            };
            Some(MachineEvent {
                id: format!("claim:{claim}"),
                source: MachineEventSource::JobRecords,
                at,
                kind: MachineEventKind::Job,
                unit: None,
                manager: None,
                process: None,
                owner: job.owner,
                // A signal says more than a failure; an exit status is
                // the detail's.
                text: match exit > 128 {
                    true => format!("{} failed: killed", called("GPU", &job.name)),
                    false => format!("{} failed", called("GPU", &job.name)),
                },
                detail,
                is_private: job.is_private,
            })
        })
        .collect();
    Ok((events, unread))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    const SLICE: &str = "user.slice/user-1000.slice/user@1000.service/heavyjobs.slice";
    const HOSTS: &str = "user.slice/user-1000.slice/user@1000.service/hostjobs.slice";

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
            appeared("g-fail", "host-b.scope", &format!("{HOSTS}/host-b.scope")),
            appeared("g-ok", "heavy-c.scope", &format!("{SLICE}/heavy-c.scope")),
            appeared(
                "g-stopped",
                "heavy-d.scope",
                &format!("{SLICE}/heavy-d.scope"),
            ),
            appeared("g-hidden", "host-e.scope", &format!("{HOSTS}/host-e.scope")),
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
        let private = PrivateList {
            list: Some(list),
            home: None,
        };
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
        // The later of groups.jsonl's start and claims.jsonl's.
        let claims_began =
            at_of(include_str!("../../../contract/tests/claims-sample.jsonl")).unwrap();
        assert_eq!(read.source.holds_from, Some(claims_began.max(500)));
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
                    "Heavy job korpi failed",
                    Some("korpi"),
                    false
                ),
                (
                    "group:g-hidden",
                    "Private heavy job was stopped for memory",
                    None,
                    true
                ),
            ]
        );
        let hidden = &read.events[2];
        // A private job's scope is not named; another's is.
        assert_eq!(
            (hidden.unit.as_deref(), hidden.manager.as_ref()),
            (None, None)
        );
        assert_eq!(read.events[0].unit.as_deref(), Some("heavy-a.scope"));
        assert_eq!(read.events[1].unit.as_deref(), Some("host-b.scope"));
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
                    "GPU job ahjo failed"
                ),
                (
                    "claim:00000000000000000000000000000008",
                    "GPU job ahjo failed"
                ),
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A job of Host's with the card that failed is told once: from its
    /// claim, or from its group when that told a stop for memory. One
    /// without the card that only exits badly is not told.
    #[test]
    fn hosts_failed_gpu_jobs_are_told_once_and_unread_claims_are_counted() {
        let (dir, private, _) = records("host");
        let window = Window {
            from: 0,
            until: 1_900_000_000_000,
            now: 1_000_000,
        };
        let before = read(Some(&dir), &private, window).events.len();
        let claims = dir.join("claims.jsonl");
        let mut text = std::fs::read_to_string(&claims).unwrap();
        let sample = include_str!("../../../contract/tests/claims-sample.jsonl");
        let like = sample
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .find(|line| line["event"] == "asked" && line["by"] == "gpu_lock")
            .unwrap();
        // `e` is the hidden job whose group told a stop for memory.
        for (claim, has_card) in [("card", true), ("plain", false), ("e", true)] {
            let mut asked = like.clone();
            asked["claim"] = claim.into();
            asked["by"] = "host".into();
            if !has_card {
                asked["declared"]["gpu"] = serde_json::Value::Null;
            }
            let released = json!({"v": 1, "boot_id": "b", "claim": claim, "at": 1797200009000_u64,
                "lost": 0, "event": "released", "exit": 3, "ended_by": "self"});
            text += &format!("{asked}\n{released}\n");
        }
        text += "\n{\"event\":\"released\",\"v\":1,\"bo\n";
        std::fs::write(&claims, text).unwrap();
        let read = read(Some(&dir), &private, window);
        assert_eq!(read.events.len(), before + 1);
        let event = read.events.last().unwrap();
        assert_eq!(
            (event.id.as_str(), event.text.as_str()),
            ("claim:card", "GPU job ahjo failed")
        );
        assert!(event.detail.contains("as Host recorded it"), "{event:?}");
        assert_eq!(
            read.source.not_read.as_deref(),
            Some("claims.jsonl: 1 line could not be read")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// It may be one inside, of which no more was found.
    #[test]
    fn a_job_in_a_folder_above_a_private_one_names_neither_itself_nor_its_program() {
        let (dir, private, _) = records("above");
        let privacy = crate::meter::hours::Privacy::read(&private);
        let above = named(&privacy, dir.to_str(), Some("secret-tool"));
        assert_eq!((above.name.as_str(), above.is_private), (HEAVY_JOB, true));
        assert_eq!((above.program, above.owner), (None, None));
        let beside = named(&privacy, Some("/srv/ahjo"), Some("cargo"));
        assert_eq!((beside.name.as_str(), beside.is_private), ("ahjo", false));
        assert_eq!(beside.program.as_deref(), Some("cargo"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_the_private_list_no_job_is_named() {
        let (dir, mut private, _) = records("unlisted");
        private.list = Some(dir.join("missing.json"));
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

    #[test]
    fn a_lines_time_and_id_are_read_without_parsing_it() {
        let line = r#"{"event":"ended","group":"g:1","last_sample_at":5,"at":1797,"x":"\"at\":9"}"#;
        assert_eq!(at_of(line), Some(1797));
        assert_eq!(text_of(line, "group"), Some("g:1"));
        assert_eq!(at_of(r#"{"at":null}"#), None);
    }
}
