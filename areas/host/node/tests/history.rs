//! `heavy_list` over records a test writes: claims, groups, attribution
//! and samples in a folder of its own.
#![cfg(target_os = "linux")]

use std::io::Write;
use std::path::PathBuf;

use ahjo_host::history;
use ahjo_host::meter::hours::{self, PrivateList};
use ahjo_host_contract::claims::{GpuNeed, WaitReason};
use ahjo_host_contract::history::{HeavyList, HeavyListed, JobOutcome, PastJob};
use ahjo_host_contract::record::Measured;
use serde_json::{Value, json};

const HOUR: u64 = 3_600_000;
const NOW: u64 = 1_800_000_000_000;
const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

struct Records {
    dir: PathBuf,
    private: PrivateList,
}

impl Records {
    fn new(label: &str) -> Records {
        let dir = ahjo_testkit::fresh_dir(label);
        let list = dir.join("private.json");
        std::fs::write(&list, r#"{"roots": [{"path": "/w/secret"}]}"#).unwrap();
        for file in ["claims.jsonl", "groups.jsonl", "attribution.jsonl"] {
            std::fs::write(dir.join(file), "").unwrap();
        }
        Records {
            dir,
            private: PrivateList {
                list: Some(list),
                home: None,
            },
        }
    }

    fn add(&self, file: &str, line: Value) {
        let path = self.dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }

    fn claim(&self, claim: &str, at: u64, event: Value) {
        let mut line = json!({"v": 1, "boot_id": "b", "claim": claim, "at": at, "lost": 0});
        line.as_object_mut()
            .unwrap()
            .extend(event.as_object().unwrap().clone());
        self.add("claims.jsonl", line);
    }

    /// Its session's own id is `key-` and the claim's name up to a dot.
    fn asked(&self, claim: &str, at: u64, by: &str, folder: Value) {
        self.asked_within(claim, at, by, folder, None);
    }

    fn asked_within(&self, claim: &str, at: u64, by: &str, folder: Value, within: Option<&str>) {
        let heavy = by == "heavy";
        let settings = match heavy {
            true => json!({"heavy": {"pool": 1, "slots": 2, "wsl_floor": 1, "windows_floor": 1,
                "windows_ramp_ms": 1, "front_after_ms": null, "gives_up_after_ms": null}}),
            false => json!({"gpu_lock": {"headroom": 1, "passes_max": 1}}),
        };
        let memory = heavy.then_some(4096 * MIB);
        self.claim(
            claim,
            at,
            json!({"event": "asked", "by": by, "how": if heavy { "run" } else { "wrapper" },
                "pid": 7, "program": "cargo", "user": {"uid": 1000, "name": null},
                "project_folder": folder,
                "session": {"tmux_pane": "%1", "harness": "claude-code", "key": format!("key-{}", claim.split('.').next().unwrap())},
                "within": within, "priority": null,
                "declared": {"wsl_memory": memory, "windows_memory": null, "gpu": null},
                "applied": {"wsl_memory": memory, "windows_memory": 0,
                            "gpu": if heavy { Value::Null } else { json!("whole") }},
                "settings": settings}),
        );
    }

    fn waited(&self, claim: &str, at: u64, reason: &str) {
        let readings = json!({"heavy": {"pool_used": 0, "pool_pending": 0, "wsl_available": 0,
            "windows_available": 0, "windows_ramping": 0}});
        self.claim(
            claim,
            at,
            json!({"event": "waited", "reason": reason, "numbers": null, "readings": readings}),
        );
    }

    fn granted(&self, claim: &str, at: u64, unit: Option<&str>) {
        let readings = json!({"heavy": {"pool_used": 0, "pool_pending": 0, "wsl_available": 0,
            "windows_available": 0, "windows_ramping": 0}});
        self.claim(
            claim,
            at,
            json!({"event": "granted", "unit": unit, "readings": readings}),
        );
    }

    /// The scope `unit` appears, belonging to the session `session`.
    fn appeared(&self, unit: &str, at: u64, session: &str) {
        self.appeared_in(unit, at, session, "/w/ahjo");
    }

    fn appeared_in(&self, unit: &str, at: u64, session: &str, folder: &str) {
        self.add(
            "groups.jsonl",
            json!({"event": "appeared", "v": 1, "group": format!("g-{unit}"), "at": at,
                   "path": format!("user.slice/heavyjobs.slice/{unit}"), "unit": unit,
                   "uid": 1000, "cadence": "job", "found": "event"}),
        );
        self.add(
            "attribution.jsonl",
            json!({"v": 1, "group": format!("g-{unit}"), "at": at, "pid": 7, "program": "cargo",
                   "user": {"uid": 1000, "name": null}, "project_folder": folder,
                   "session": {"name": session, "tmux_id": "$1", "harness": null, "key": null},
                   "heavy": null, "gpu": null}),
        );
    }

    fn sample(&self, unit: &str, t: u64, held: u64, peak: u64) {
        self.add(
            &format!("series/{}.jsonl", hours::day(t)),
            json!({"v": 1, "group": format!("g-{unit}"), "t": t, "current": peak,
                   "memory_peak": peak, "anon": held - 2, "shmem": 1, "kernel": 1, "file": 0,
                   "file_mapped": 0, "swap": 0, "swap_peak": 0, "ceiling": null,
                   "ceiling_hits": 0, "oom_kills": 0, "refaults_file": 0, "major_faults": 0,
                   "mem_pressure_some_us": 0, "mem_pressure_full_us": 0,
                   "io_pressure_some_us": 0, "cpu_usec": t % 1000, "pids": 1}),
        );
    }

    fn ended(&self, unit: &str, at: u64, result: &str, peak: Option<u64>) {
        self.add(
            "groups.jsonl",
            json!({"event": "ended", "v": 1, "group": format!("g-{unit}"), "at": at,
                   "noticed_at": at, "last_sample_at": at,
                   "ending": {"result": result, "stopped": false, "kernel_oom_kills": 0,
                              "oomd_killed": null, "oom_memcg": null, "cpu_usec": 9000,
                              "memory_peak": peak, "swap_peak": null}}),
        );
    }

    fn show(&self, args: HeavyList) -> HeavyListed {
        history::show(Some(&self.dir), &self.private, args, "n".into(), NOW).unwrap()
    }
}

fn job<'a>(shown: &'a HeavyListed, claim: &str) -> &'a PastJob {
    shown.jobs.iter().find(|j| j.claim == claim).unwrap()
}

/// What the meter read of a job between and after its samples counts too.
#[test]
fn a_job_held_what_its_end_says_it_held() {
    let r = Records::new("history-held-peak");
    r.asked("a", NOW - HOUR, "heavy", json!("/w/ahjo"));
    r.granted("a", NOW - HOUR + 1000, Some("heavy-a.scope"));
    r.appeared("heavy-a.scope", NOW - HOUR + 1100, "lead");
    r.sample("heavy-a.scope", NOW - HOUR + 2000, 300 * MIB, 400 * MIB);
    r.add(
        "groups.jsonl",
        json!({"event": "ended", "v": 1, "group": "g-heavy-a.scope", "at": NOW - HOUR + 3000,
               "noticed_at": NOW - HOUR + 3000, "last_sample_at": NOW - HOUR + 2000,
               "held_peak": 700 * MIB, "ending": {"not_measured": "x"}}),
    );
    let shown = r.show(HeavyList::default());
    assert_eq!(job(&shown, "a").held_at_least, Measured::Value(700 * MIB));
}

#[test]
fn a_job_tells_who_asked_its_wait_what_it_held_and_how_it_ended() {
    let r = Records::new("history-job");
    // It ran over midnight: its samples lie in two days' files.
    let midnight = NOW - NOW % (24 * HOUR);
    let at = midnight - 60_000;
    r.asked("a", at, "heavy", json!("/w/ahjo"));
    r.waited("a", at + 5, "slots");
    r.waited("a", at + 9, "pool");
    r.granted("a", at + 10_000, Some("heavy-a.scope"));
    r.appeared("heavy-a.scope", at + 10_100, "lead");
    r.sample("heavy-a.scope", midnight - 1000, 900 * MIB, 1000 * MIB);
    r.sample("heavy-a.scope", midnight + 1000, 300 * MIB, 2000 * MIB);
    // Another group's samples are not its own.
    r.sample("other.service", midnight + 1000, 9000 * MIB, 9000 * MIB);
    r.ended(
        "heavy-a.scope",
        midnight + 2000,
        "exit-code",
        Some(2100 * MIB),
    );

    let shown = r.show(HeavyList::default());
    let a = job(&shown, "a");
    assert_eq!(a.project.as_deref(), Some("ahjo"));
    assert_eq!(a.program.as_deref(), Some("cargo"));
    assert_eq!(a.session.as_deref(), Some("lead"));
    assert_eq!(a.harness_session.as_deref(), Some("key-a"));
    assert_eq!(a.waited_ms, Some(10_000));
    assert_eq!(a.waited_for, [WaitReason::Slots, WaitReason::Pool]);
    assert_eq!(a.reserved_memory, Some(4096 * MIB));
    assert_eq!(a.outcome, JobOutcome::Failed);
    assert!(shown.not_read.is_empty(), "{:?}", shown.not_read);
    assert_eq!(a.ended_at, Some(midnight + 2000));
    assert_eq!(a.held_at_least, Measured::Value(900 * MIB));
    assert_eq!(a.touched, Measured::Value(2100 * MIB));
    assert_eq!(a.cpu_usec, Measured::Value(9000));
}

#[test]
fn a_gpu_job_a_refusal_and_a_silent_asker_say_what_is_known() {
    let r = Records::new("history-kinds");
    let at = NOW - HOUR;
    r.asked("gpu", at, "gpu_lock", json!("/w/ahjo"));
    r.granted("gpu", at + 50, None);
    r.claim("gpu", at + 900, json!({"event": "released", "exit": 3}));
    r.asked("no", at + 1, "heavy", json!("/w/ahjo"));
    r.claim(
        "no",
        at + 2,
        json!({"event": "refused", "why": "asker_gave_up"}),
    );
    r.asked("silent", at + 3, "heavy", json!("/w/ahjo"));
    r.asked("runs", at + 4, "heavy", json!("/w/ahjo"));
    r.granted("runs", at + 5, Some("heavy-r.scope"));
    r.appeared("heavy-r.scope", at + 6, "lead");
    r.asked("lost", at + 7, "heavy", json!("/w/ahjo"));
    r.granted("lost", at + 8, Some("heavy-never-seen.scope"));

    let shown = r.show(HeavyList::default());
    let ids: Vec<&str> = shown.jobs.iter().map(|j| j.claim.as_str()).collect();
    assert_eq!(ids, ["lost", "runs", "silent", "no", "gpu"]);
    let gpu = job(&shown, "gpu");
    assert_eq!((gpu.outcome, gpu.exit), (JobOutcome::Failed, Some(3)));
    assert_eq!(gpu.ended_at, Some(at + 900));
    assert_eq!(job(&shown, "no").outcome, JobOutcome::Refused);
    assert_eq!(job(&shown, "silent").outcome, JobOutcome::NoAnswer);
    assert_eq!(job(&shown, "runs").outcome, JobOutcome::Running);
    assert_eq!(job(&shown, "lost").outcome, JobOutcome::NoEnd);
    // What is not measured says why, and never reads as zero.
    for (claim, why) in [
        ("gpu", "the meter saw no heavy job it ran through"),
        ("no", "no start of it is recorded"),
        ("silent", "no start of it is recorded"),
        ("runs", "a day of its samples could not be read"),
        ("lost", "the meter saw no scope of it"),
    ] {
        assert_eq!(
            job(&shown, claim).held_at_least,
            Measured::not(why),
            "{claim}"
        );
    }
    assert_eq!(shown.not_read.len(), 1, "{:?}", shown.not_read);
    // With the day's samples there and none of them its own.
    r.sample("other.service", at + 10, 9 * MIB, 9 * MIB);
    let shown = r.show(HeavyList::default());
    let runs = job(&shown, "runs");
    assert_eq!(
        runs.held_at_least,
        Measured::not("it has not been sampled yet")
    );
    assert!(shown.not_read.is_empty());
}

#[test]
fn a_job_the_meter_no_longer_finds_does_not_run_for_good() {
    let r = Records::new("history-gone");
    let at = NOW - HOUR;
    r.asked("a", at, "heavy", json!("/w/ahjo"));
    r.granted("a", at + 5, Some("heavy-a.scope"));
    r.appeared("heavy-a.scope", at + 6, "lead");
    r.add(
        "groups.jsonl",
        json!({"event": "started", "v": 1, "at": at + 900, "node": "n", "build": "x",
               "boot_id": "b2", "gap_from": at + 500, "continuing": []}),
    );
    assert_eq!(
        job(&r.show(HeavyList::default()), "a").outcome,
        JobOutcome::NoEnd
    );
}

#[test]
fn a_private_job_tells_times_and_sizes_only() {
    let r = Records::new("history-private");
    let at = NOW - HOUR;
    let not_known = json!({"not_measured": "gone"});
    for (n, folder) in [json!("/w/secret/plan"), not_known].into_iter().enumerate() {
        let (claim, unit) = (format!("p{n}"), format!("heavy-p{n}.scope"));
        r.asked(&claim, at, "heavy", folder);
        r.granted(&claim, at + 5, Some(&unit));
        r.appeared(&unit, at + 6, "secret-session");
        r.sample(&unit, at + 2000, 10 * MIB, 10 * MIB);
    }
    let shown = r.show(HeavyList::default());
    for claim in ["p0", "p1"] {
        let p = job(&shown, claim);
        assert!(p.withheld);
        assert_eq!(p.held_at_least, Measured::Value(10 * MIB));
        let text = serde_json::to_string(p).unwrap();
        for word in ["secret", "plan", "cargo", "key-p", "claude"] {
            assert!(!text.contains(word), "{word}: {text}");
        }
    }
    // Asking for a private session or project finds nothing, so an empty
    // answer does not confirm it either.
    for args in [
        HeavyList {
            session: Some("secret-session".into()),
            ..Default::default()
        },
        HeavyList {
            session: Some("key-p0".into()),
            ..Default::default()
        },
        HeavyList {
            project: Some("plan".into()),
            ..Default::default()
        },
    ] {
        assert!(r.show(args).jobs.is_empty());
    }
}

#[test]
fn while_the_private_list_does_not_read_no_job_is_named() {
    let mut r = Records::new("history-unread");
    r.private.list = Some(r.dir.join("missing.json"));
    r.asked("a", NOW - HOUR, "heavy", json!("/w/ahjo"));
    let shown = r.show(HeavyList::default());
    assert!(shown.unnamed.is_some());
    let a = job(&shown, "a");
    assert!(a.withheld);
    assert_eq!(
        (&a.project, &a.program, &a.harness_session),
        (&None, &None, &None)
    );
}

#[test]
fn the_span_the_project_the_session_and_the_limit_choose_the_jobs() {
    let r = Records::new("history-choose");
    r.asked("old", NOW - 30 * HOUR, "heavy", json!("/w/ahjo"));
    r.asked("a", NOW - 3 * HOUR, "heavy", json!("/w/ahjo"));
    r.asked("b", NOW - 2 * HOUR, "heavy", json!("/w/korpi"));
    r.asked("c", NOW - HOUR, "heavy", json!("/w/ahjo"));
    r.granted("c", NOW - HOUR + 1, Some("heavy-c.scope"));
    r.appeared("heavy-c.scope", NOW - HOUR + 2, "lead");
    let ids = |args: HeavyList| -> (Vec<String>, u32) {
        let shown = r.show(args);
        (
            shown.jobs.into_iter().map(|j| j.claim).collect(),
            shown.left_out,
        )
    };
    let all = HeavyList::default;
    assert_eq!(ids(all()).0, ["c", "b", "a"]);
    assert_eq!(
        ids(HeavyList {
            days: Some(2),
            ..all()
        })
        .0
        .len(),
        4
    );
    assert_eq!(
        ids(HeavyList {
            project: Some("ahjo".into()),
            ..all()
        })
        .0,
        ["c", "a"]
    );
    assert_eq!(
        ids(HeavyList {
            session: Some("lead".into()),
            ..all()
        })
        .0,
        ["c"]
    );
    assert_eq!(
        ids(HeavyList {
            session: Some("key-b".into()),
            ..all()
        })
        .0,
        ["b"]
    );
    assert_eq!(
        ids(HeavyList {
            limit: Some(1),
            ..all()
        }),
        (vec!["c".into()], 2)
    );
    // The claims begin inside a longer span, and the answer says so.
    let shown = r.show(HeavyList {
        days: Some(8),
        ..all()
    });
    assert_eq!(shown.recorded_from, Some(NOW - 30 * HOUR));
    for bad in [
        HeavyList {
            days: Some(0),
            ..all()
        },
        HeavyList {
            days: Some(32),
            ..all()
        },
        HeavyList {
            limit: Some(501),
            ..all()
        },
    ] {
        assert!(history::show(Some(&r.dir), &r.private, bad, "n".into(), NOW).is_err());
    }
}

#[test]
fn a_gpu_job_is_named_and_measured_by_the_heavy_job_it_ran_through() {
    let r = Records::new("history-through");
    let at = NOW - HOUR;
    r.asked("gpu", at, "gpu_lock", json!("/w/ahjo"));
    r.granted("gpu", at + 50, None);
    r.asked_within("heavy", at + 60, "heavy", json!("/w/ahjo"), Some("gpu"));
    r.granted("heavy", at + 70, Some("heavy-h.scope"));
    r.appeared("heavy-h.scope", at + 80, "lead");
    r.sample("heavy-h.scope", at + 2000, 50 * MIB, 60 * MIB);
    let running = r.show(HeavyList::default());
    assert_eq!(job(&running, "gpu").outcome, JobOutcome::Running);
    r.ended("heavy-h.scope", at + 3000, "success", None);
    r.claim("gpu", at + 3100, json!({"event": "released", "exit": 1}));

    let shown = r.show(HeavyList {
        session: Some("lead".into()),
        ..Default::default()
    });
    let (gpu, heavy) = (job(&shown, "gpu"), job(&shown, "heavy"));
    assert_eq!(gpu.held_at_least, Measured::Value(50 * MIB));
    assert_eq!(gpu.outcome, JobOutcome::Failed);
    // systemd's word on a scope is not its command's.
    assert_eq!(heavy.outcome, JobOutcome::Ended);
    assert_eq!(heavy.within.as_deref(), Some("gpu"));
}

#[test]
fn a_job_the_meter_saw_in_a_private_folder_is_not_named_by_its_claim() {
    let r = Records::new("history-attributed");
    let at = NOW - HOUR;
    // The claim's folder is the nearest project above the private one.
    r.asked("above", at, "heavy", json!("/w"));
    r.asked("seen", at + 1, "heavy", json!("/w/ahjo"));
    r.granted("seen", at + 5, Some("heavy-s.scope"));
    r.appeared_in("heavy-s.scope", at + 6, "lead", "/w/secret");
    r.asked_within("inside", at + 7, "heavy", json!("/w/ahjo"), Some("seen"));
    r.granted("inside", at + 8, Some("heavy-i.scope"));
    r.appeared("heavy-i.scope", at + 9, "desk-secret");
    let shown = r.show(HeavyList::default());
    for claim in ["above", "seen"] {
        let job = job(&shown, claim);
        assert!(job.withheld, "{claim}");
        assert_eq!((&job.project, &job.session), (&None, &None), "{claim}");
    }
    // A public job may be named, but not what ties it to the private one.
    let inside = job(&shown, "inside");
    assert_eq!(inside.project.as_deref(), Some("ahjo"));
    assert_eq!((&inside.within, &inside.session), (&None, &None));
    assert_eq!(inside.harness_session, None);
}

#[test]
fn a_job_recorded_without_its_private_folder_is_not_named() {
    let r = Records::new("history-private-folder");
    let at = NOW - HOUR;
    let private = ahjo_host_contract::record::PRIVATE_FOLDER;
    // By its claim, and by what the meter saw though the claim named one.
    r.asked("a", at, "heavy", json!(private));
    r.granted("a", at, Some("heavy-a.scope"));
    r.appeared_in("heavy-a.scope", at, "lead", private);
    r.asked("b", at, "heavy", json!("/w/ahjo"));
    r.granted("b", at, Some("heavy-b.scope"));
    r.appeared_in("heavy-b.scope", at, "lead", private);
    let shown = r.show(HeavyList::default());
    for claim in ["a", "b"] {
        let job = serde_json::to_string(job(&shown, claim)).unwrap();
        for word in ["cargo", "lead", "ahjo", private] {
            assert!(!job.contains(word), "{word} in {job}");
        }
    }
}

#[test]
fn only_the_days_the_listed_jobs_ran_in_are_read() {
    let r = Records::new("history-days");
    let day = 24 * HOUR;
    for (claim, at) in [("old", NOW - 3 * day), ("new", NOW - HOUR)] {
        let unit = format!("heavy-{claim}.scope");
        r.asked(claim, at, "heavy", json!("/w/ahjo"));
        r.granted(claim, at + 5, Some(&unit));
        r.appeared(&unit, at + 6, "lead");
        r.ended(&unit, at + 3000, "success", None);
    }
    r.sample("heavy-new.scope", NOW - HOUR + 2000, 5 * MIB, 5 * MIB);
    // The older day cannot be read: an answer that opens it says so.
    let old = format!("series/{}.jsonl", hours::day(NOW - 3 * day));
    std::fs::create_dir_all(r.dir.join(old)).unwrap();
    let ask = |limit| {
        r.show(HeavyList {
            days: Some(8),
            limit: Some(limit),
            ..Default::default()
        })
    };
    assert!(ask(1).not_read.is_empty());
    let both = ask(2);
    assert_eq!(both.not_read.len(), 1);
    let why = Measured::not("a day of its samples could not be read");
    assert_eq!(job(&both, "old").held_at_least, why);
    assert_eq!(job(&both, "new").held_at_least, Measured::Value(5 * MIB));
}

#[test]
fn a_refused_job_is_named_by_another_of_its_session() {
    let r = Records::new("history-session");
    let at = NOW - HOUR;
    for (session, name) in [("a", "lead"), ("b", "desk-secret")] {
        let unit = format!("heavy-{session}.scope");
        let (seen, refused) = (format!("{session}.seen"), format!("{session}.refused"));
        r.asked(&seen, at, "heavy", json!("/w/ahjo"));
        r.granted(&seen, at + 5, Some(&unit));
        r.appeared(&unit, at + 6, name);
        r.asked(&refused, at + 7, "heavy", json!("/w/ahjo"));
        r.claim(
            &refused,
            at + 8,
            json!({"event": "refused", "why": "asker_gave_up"}),
        );
    }
    let of = |session: &str| {
        r.show(HeavyList {
            session: Some(session.into()),
            ..Default::default()
        })
    };
    assert_eq!(of("lead").jobs.len(), 2);
    assert_eq!(of("key-a").jobs.len(), 2);
    // A session under a private name is told by neither its name nor its
    // id, on any of its jobs.
    assert!(of("desk-secret").jobs.is_empty());
    assert!(of("key-b").jobs.is_empty());
}

#[test]
fn without_the_attribution_no_job_is_named() {
    let r = Records::new("history-no-attribution");
    std::fs::remove_file(r.dir.join("attribution.jsonl")).unwrap();
    r.asked("a", NOW - HOUR, "heavy", json!("/w/ahjo"));
    let shown = r.show(HeavyList::default());
    assert!(job(&shown, "a").withheld);
    assert!(shown.not_read.iter().any(|why| why.contains("attribution")));
    assert!(shown.unnamed.is_some());
}

/// Host's claims stand beside the others: measured by the scope `granted`
/// names, ended by their own line, and a line written twice counts once.
#[test]
fn a_host_job_is_listed_as_the_others_are() {
    let r = Records::new("history-host");
    let at = NOW - HOUR;
    let asked = json!({"event": "asked", "by": "host", "how": "run", "pid": 7,
        "program": "cargo", "user": {"uid": 1000, "name": null}, "project_folder": "/w/ahjo",
        "session": {"not_measured": "none"}, "within": null, "priority": null, "class": "agent",
        "declared": {"wsl_memory": null, "windows_memory": null, "gpu": null},
        "applied": {"wsl_memory": GIB, "wsl_ceiling": 4 * GIB, "windows_memory": 0,
                    "gpu": null, "all_cores": true},
        "settings": {"host": {"pool": 1, "wsl_total": 1, "wsl_floor": 1, "windows_floor": 1,
            "windows_ramp_ms": 1, "all_core_jobs": 2, "gpu_headroom": 1, "front_after_ms": 1,
            "repeated_within_ms": 1}}});
    let readings = json!({"host": {"pool_held": 0, "pool_other": 0, "wsl_available": 0,
        "windows_available": 0, "gpu_total": 0, "gpu_free": 0, "granted": 1}});
    let waited = |behind: bool| {
        let mut event = json!({"event": "waited", "reason": "pool", "numbers": null,
            "readings": readings});
        if behind {
            event["behind_another"] = true.into();
        }
        event
    };
    for _ in 0..2 {
        r.claim("a", at, asked.clone());
        r.claim("a", at + 1, waited(false));
        r.claim("a", at + 2, waited(true));
        r.claim(
            "a",
            at + 1000,
            json!({"event": "granted", "unit": "host-a.scope", "readings": readings}),
        );
        r.claim(
            "a",
            at + 9000,
            json!({"event": "released", "exit": 0, "ended_by": "self"}),
        );
    }
    r.appeared("host-a.scope", at + 1100, "lead");
    r.sample("host-a.scope", at + 2000, 300 * MIB, 400 * MIB);
    let shown = r.show(HeavyList::default());
    assert_eq!(shown.jobs.len(), 1);
    assert!(shown.not_read.is_empty(), "{:?}", shown.not_read);
    let a = job(&shown, "a");
    assert_eq!((a.outcome, a.exit), (JobOutcome::Done, Some(0)));
    assert_eq!(a.waited_for, [WaitReason::Pool]);
    assert_eq!(a.waited_ms, Some(1000));
    assert_eq!(a.reserved_memory, Some(GIB));
    assert_eq!(a.held_at_least, Measured::Value(300 * MIB));
}

/// The lines of the two changes are not in the order they were made.
#[test]
fn a_job_that_changed_its_room_shows_what_it_had_last() {
    let r = Records::new("history-changed");
    let at = NOW - HOUR;
    r.asked("a", at, "heavy", json!("/w/ahjo"));
    r.granted("a", at + 1000, None);
    let readings = json!({"heavy": {"pool_used": 0, "pool_pending": 0, "wsl_available": 0,
        "windows_available": 0, "windows_ramping": 0}});
    let room = |memory: u64, gpu: Value| json!({"wsl_memory": memory, "gpu": gpu});
    let small = room(GIB, Value::Null);
    let large = room(6 * GIB, json!({"memory": 2 * GIB}));
    for (after, from, to) in [(3000, &small, &large), (2000, &large, &small)] {
        r.claim(
            "a",
            at + after,
            json!({"event": "changed", "from": from, "to": to, "waited_ms": 5,
                   "readings": readings}),
        );
    }
    let shown = r.show(HeavyList::default());
    assert!(shown.not_read.is_empty(), "{:?}", shown.not_read);
    let a = job(&shown, "a");
    assert_eq!(a.reserved_memory, Some(6 * GIB));
    assert_eq!(a.gpu, Some(GpuNeed::Memory(2 * GIB)));
    assert_eq!(a.waited_ms, Some(1000));
}

#[test]
fn claims_that_cannot_be_read_are_counted() {
    let r = Records::new("history-unread");
    r.asked("a", NOW - HOUR, "heavy", json!("/w/ahjo"));
    let claims = r.dir.join("claims.jsonl");
    let mut bytes = std::fs::read(&claims).unwrap();
    bytes.extend(b"\n{\"event\":\"asked\",\"program\":\"\xc3\n");
    std::fs::write(&claims, bytes).unwrap();
    r.claim("b", NOW - HOUR, json!({"event": "from a newer tool"}));
    let shown = r.show(HeavyList::default());
    assert_eq!(shown.jobs.len(), 1);
    assert_eq!(
        shown.not_read,
        ["claims.jsonl: 2 lines could not be read"],
        "an empty line is none"
    );
}
