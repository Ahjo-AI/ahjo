//! `heavy_show` over records a test writes: heavy's claims and the meter's
//! groups in a folder of its own, and a process table of its own for which
//! boot this is and which asking processes still run.
#![cfg(target_os = "linux")]

use std::io::Write;
use std::path::PathBuf;

use ahjo_host::heavy::Heavy;
use ahjo_host_contract::heavy::{HeavyHour, HeavyTally};
use serde_json::{Value, json};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const NOW: u64 = 1_800_000_000_000;
const BOOT: &str = "this-boot";
/// When the machine booted, Unix ms: whole seconds, as `/proc/stat` says.
const BOOTED: u64 = NOW - 10 * DAY;
const SLICE: &str = "user.slice/user-1000.slice/user@1000.service/heavyjobs.slice";
const HOSTS: &str = "user.slice/user-1000.slice/user@1000.service/hostjobs.slice";
/// What a claim carries that must never reach the answer.
const PRIVATE: [&str; 5] = [
    "/home/u/secret-project",
    "secret-program",
    "%77",
    "secret-session-key",
    "secret-name",
];

struct Records {
    dir: PathBuf,
    proc: PathBuf,
}

impl Records {
    fn new(label: &str) -> Records {
        let dir = ahjo_testkit::fresh_dir(label);
        let proc = dir.join("proc");
        std::fs::create_dir_all(proc.join("sys/kernel/random")).unwrap();
        std::fs::write(proc.join("sys/kernel/random/boot_id"), format!("{BOOT}\n")).unwrap();
        std::fs::write(
            proc.join("stat"),
            format!("cpu  1 2 3 4\nbtime {}\nprocesses 9\n", BOOTED / 1000),
        )
        .unwrap();
        Records { dir, proc }
    }

    fn add(&self, file: &str, line: Value) {
        self.add_text(file, &format!("{line}\n"));
    }

    fn add_text(&self, file: &str, text: &str) {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(file))
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    /// A process that still runs, started at boot.
    fn runs(&self, pid: u32) {
        self.runs_from(pid, BOOTED);
    }

    /// A process that runs, started at `at`: its `stat`, its name holding
    /// a space and a parenthesis, its start in ticks after boot.
    fn runs_from(&self, pid: u32, at: u64) {
        let dir = self.proc.join(pid.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let ticks = (at - BOOTED) / 10;
        let middle = vec!["0"; 18].join(" ");
        std::fs::write(
            dir.join("stat"),
            format!("{pid} (my (prog) x) S {middle} {ticks} 0 0\n"),
        )
        .unwrap();
    }

    fn asked(&self, claim: &str, at: u64, pid: u32, boot: &str) {
        self.asked_of("heavy", claim, at, pid, boot);
    }

    fn asked_of(&self, by: &str, claim: &str, at: u64, pid: u32, boot: &str) {
        self.add(
            "claims.jsonl",
            json!({"event": "asked", "v": 1, "boot_id": boot, "claim": claim, "at": at, "lost": 0,
                   "by": by, "how": "run", "pid": pid, "program": PRIVATE[1],
                   "user": {"uid": 1000, "name": PRIVATE[4]}, "project_folder": PRIVATE[0],
                   "session": {"tmux_pane": PRIVATE[2], "harness": "claude-code", "key": PRIVATE[3]},
                   "within": null, "priority": null,
                   "declared": {"wsl_memory": 1, "windows_memory": null, "gpu": null},
                   "applied": {"wsl_memory": 1, "windows_memory": 0, "gpu": null},
                   "settings": {"heavy": {"pool": 1, "slots": 1, "wsl_floor": 1, "windows_floor": 1,
                       "windows_ramp_ms": 1, "front_after_ms": null, "gives_up_after_ms": null}}}),
        );
    }

    fn granted(&self, claim: &str, at: u64, unit: &str) {
        self.add(
            "claims.jsonl",
            json!({"event": "granted", "v": 1, "boot_id": BOOT, "claim": claim, "at": at, "lost": 0,
                   "unit": unit, "readings": {"heavy": {"pool_used": 0, "pool_pending": 0,
                   "wsl_available": 0, "windows_available": 0, "windows_ramping": 0}}}),
        );
    }

    fn refused(&self, claim: &str, at: u64) {
        self.add(
            "claims.jsonl",
            json!({"event": "refused", "v": 1, "boot_id": BOOT, "claim": claim, "at": at,
                   "lost": 0, "why": "asker_gave_up"}),
        );
    }

    fn appeared(&self, group: &str, at: u64, unit: &str) {
        let slice = match unit.starts_with("host-") {
            true => HOSTS,
            false => SLICE,
        };
        self.add(
            "groups.jsonl",
            json!({"event": "appeared", "v": 1, "group": group, "at": at,
                   "path": format!("{slice}/{unit}"), "unit": unit, "uid": 1000,
                   "cadence": "job", "found": "event"}),
        );
    }

    fn ended(&self, group: &str, at: u64, result: &str, kills: u32) {
        self.add(
            "groups.jsonl",
            json!({"event": "ended", "v": 1, "group": group, "at": at, "noticed_at": at,
                   "last_sample_at": null, "ending": {"result": result, "stopped": false,
                   "kernel_oom_kills": kills, "oomd_killed": null, "oom_memcg": null,
                   "cpu_usec": null, "memory_peak": null, "swap_peak": null}}),
        );
    }

    /// A job asked at `at`, given room `wait` later, run and ended.
    fn job(&self, n: u32, at: u64, wait: u64, ended: u64, result: &str, kills: u32) {
        let (claim, unit, group) = (format!("c{n}"), format!("heavy-{n}.scope"), format!("g{n}"));
        self.asked(&claim, at, 100 + n, BOOT);
        self.granted(&claim, at + wait, &unit);
        self.appeared(&group, at + wait, &unit);
        self.ended(&group, ended, result, kills);
    }

    fn heavy(&self) -> Heavy {
        let mut heavy = Heavy::new(Some(self.dir.clone()), self.proc.clone());
        heavy.ticks = 100;
        heavy
    }

    fn started(&self, at: u64, continuing: &[&str]) {
        let continuing: Vec<Value> = continuing
            .iter()
            .map(|g| json!({"group": g, "path": format!("{SLICE}/{g}.scope")}))
            .collect();
        self.add(
            "groups.jsonl",
            json!({"event": "started", "v": 1, "at": at, "node": "n", "build": "b",
                   "boot_id": BOOT, "gap_from": at - 60_000, "continuing": continuing}),
        );
    }
}

fn refused_reason_parses() -> bool {
    // The test's refusal must be one the contract reads.
    serde_json::from_value::<ahjo_host_contract::claims::Refusal>(json!("asker_gave_up")).is_ok()
}

/// Waiting, running, and the day's and week's ends, as counts and
/// durations only.
#[test]
fn the_jobs_are_counted_and_their_waits_measured() {
    assert!(refused_reason_parses(), "fix the test's refusal reason");
    let r = Records::new("heavy-counted");
    // Last week: one done after a 10-minute wait, one stopped for memory.
    r.job(
        1,
        NOW - 5 * DAY,
        10 * 60_000,
        NOW - 5 * DAY + HOUR,
        "success",
        0,
    );
    r.job(2, NOW - 3 * DAY, 0, NOW - 3 * DAY + HOUR, "oom-kill", 1);
    // Today: one failed after a minute's wait, one done.
    r.job(3, NOW - 5 * HOUR, 60_000, NOW - 4 * HOUR, "exit-code", 0);
    r.job(4, NOW - 3 * HOUR, 2_000, NOW - 2 * HOUR, "success", 0);
    // Running now.
    r.asked("c5", NOW - HOUR, 105, BOOT);
    r.granted("c5", NOW - HOUR + 5_000, "heavy-5.scope");
    r.appeared("g5", NOW - HOUR + 5_000, "heavy-5.scope");
    // Waiting now, its asker running; one whose asker is gone; one from
    // the boot before; one turned away.
    r.asked("c6", NOW - 20 * 60_000, 106, BOOT);
    r.runs(106);
    r.asked("c7", NOW - 30 * 60_000, 107, BOOT);
    r.asked("c8", NOW - 40 * 60_000, 108, "the-boot-before");
    r.runs(108);
    r.asked("c9", NOW - 50 * 60_000, 109, BOOT);
    r.runs(109);
    r.refused("c9", NOW - 45 * 60_000);
    // One whose pid now belongs to a process started after it asked.
    r.asked("c11", NOW - 25 * 60_000, 111, BOOT);
    r.runs_from(111, NOW - 15 * 60_000);
    // And one whose asker seems to have started after it asked, by a
    // clock step after the host slept.
    r.asked("c13", NOW - 35 * 60_000, 113, BOOT);
    r.runs_from(113, NOW - 31 * 60_000);
    // And one whose asker started the moment it asked.
    r.asked("c12", NOW - 15 * 60_000, 112, BOOT);
    r.runs_from(112, NOW - 15 * 60_000);
    // Something not heavy's.
    r.add(
        "groups.jsonl",
        json!({"event": "appeared", "v": 1, "group": "g10", "at": NOW - HOUR,
               "path": "user.slice/user-1000.slice/user@1000.service/app.slice/other.scope",
               "unit": "other.scope", "uid": 1000, "cadence": "job", "found": "event"}),
    );

    let shown = r.heavy().show("n".into(), NOW).unwrap();
    assert_eq!(
        shown.waiting, 3,
        "only a waiting claim of this boot whose asker runs, not its pid's next holder"
    );
    assert_eq!(shown.waiting_longest_ms, Some(35 * 60_000));
    assert_eq!(shown.running, 1);
    assert_eq!(
        shown.day,
        HeavyTally {
            done: 1,
            failed: 1,
            stopped_for_memory: 0,
            end_not_read: 0,
            longest_wait_ms: Some(60_000),
        }
    );
    assert_eq!(
        shown.week,
        HeavyTally {
            done: 2,
            failed: 1,
            stopped_for_memory: 1,
            end_not_read: 0,
            longest_wait_ms: Some(10 * 60_000),
        }
    );
    // Each hour with an end or a grant: the ends where the jobs ended,
    // the waits where they were given room.
    let hour = |hour: u64, done: u32, failed: u32, memory: u32, wait: Option<u64>| HeavyHour {
        hour,
        tally: HeavyTally {
            done,
            failed,
            stopped_for_memory: memory,
            end_not_read: 0,
            longest_wait_ms: wait,
        },
    };
    assert_eq!(
        shown.hours,
        [
            hour(NOW - 5 * DAY, 0, 0, 0, Some(10 * 60_000)),
            hour(NOW - 5 * DAY + HOUR, 1, 0, 0, None),
            hour(NOW - 3 * DAY, 0, 0, 0, Some(0)),
            hour(NOW - 3 * DAY + HOUR, 0, 0, 1, None),
            hour(NOW - 5 * HOUR, 0, 0, 0, Some(60_000)),
            hour(NOW - 4 * HOUR, 0, 1, 0, None),
            hour(NOW - 3 * HOUR, 0, 0, 0, Some(2_000)),
            hour(NOW - 2 * HOUR, 1, 0, 0, None),
            hour(NOW - HOUR, 0, 0, 0, Some(5_000)),
        ]
    );
    assert_eq!(shown.waits_from, Some(NOW - 5 * DAY), "the first claim");
    assert_eq!(
        shown.ends_from,
        Some(NOW - 5 * DAY + 10 * 60_000),
        "the first group"
    );
    assert_eq!(shown.not_read, None);

    // Nothing of a claim's but its times crosses: no command, folder,
    // session or user.
    let reply = serde_json::to_string(&shown).unwrap();
    for word in PRIVATE {
        assert!(!reply.contains(word), "{word} in {reply}");
    }
}

/// A second answer reads only what was added; a file begun anew is read
/// afresh; a line still being written waits for its end.
#[test]
fn each_answer_reads_on_from_the_last() {
    let r = Records::new("heavy-tail");
    let heavy = r.heavy();
    r.job(1, NOW - 2 * HOUR, 0, NOW - HOUR, "success", 0);
    assert_eq!(heavy.show("n".into(), NOW).unwrap().day.done, 1);

    // Added since: a job, and half a line.
    r.job(2, NOW - 50 * 60_000, 0, NOW - 40 * 60_000, "exit-code", 0);
    r.add_text("groups.jsonl", "{\"event\":\"appeared\",\"v\":1,\"gro");
    let shown = heavy.show("n".into(), NOW).unwrap();
    assert_eq!(
        (shown.day.done, shown.day.failed),
        (1, 1),
        "not counted twice"
    );
    assert_eq!(shown.running, 0, "half a line is not read");
    r.add_text(
        "groups.jsonl",
        &format!(
            "up\":\"g3\",\"at\":{},\"path\":\"{SLICE}/heavy-3.scope\",\"unit\":\"heavy-3.scope\",\"uid\":1000,\"cadence\":\"job\",\"found\":\"event\"}}\n",
            NOW - 10 * 60_000
        ),
    );
    assert_eq!(
        heavy.show("n".into(), NOW).unwrap().running,
        1,
        "its end came"
    );

    // The groups begun anew: what was read of them is let go.
    std::fs::remove_file(r.dir.join("groups.jsonl")).unwrap();
    r.appeared("g4", NOW - 5 * 60_000, "heavy-4.scope");
    let shown = heavy.show("n".into(), NOW).unwrap();
    assert_eq!(shown.running, 1);
    assert_eq!(shown.day.done + shown.day.failed, 0);
}

/// The first answer starts near a week back without reading what came
/// before: a long file's old lines are passed over by halving.
#[test]
fn old_lines_are_passed_over() {
    let r = Records::new("heavy-old");
    // A year ago, many heavy jobs that started and are never seen to
    // end: read, they would be running. Then lines of no job, of which
    // the halving may read a stretch, and then this week's.
    let mut old = String::new();
    for n in 0..20_000u64 {
        let at = NOW - 400 * DAY + n * 1_000;
        old += &format!(
            "{{\"event\":\"appeared\",\"v\":1,\"group\":\"o{n}\",\"at\":{at},\"path\":\"{SLICE}/o{n}.scope\",\"unit\":\"o{n}.scope\",\"uid\":1000,\"cadence\":\"job\",\"found\":\"event\"}}\n"
        );
    }
    for n in 0..2_000u64 {
        let at = NOW - 20 * DAY + n * 1_000;
        old += &format!("{{\"event\":\"started\",\"at\":{at},\"filler\":\"{n:0>40}\"}}\n");
    }
    r.add_text("groups.jsonl", &old);
    r.add_text("claims.jsonl", "");
    r.job(1, NOW - 2 * DAY, 0, NOW - DAY - HOUR, "success", 0);
    let shown = r.heavy().show("n".into(), NOW).unwrap();
    assert_eq!(shown.running, 0, "the year-old jobs were not read");
    assert_eq!(shown.week.done, 1);
    assert_eq!(shown.ends_from, None, "the groups reach back over a week");
    assert_eq!(shown.waits_from, Some(NOW - 2 * DAY), "the claims two days");
}

/// Without records there is nothing to read; without the claims, the
/// jobs are still counted and the answer says what was not read.
#[test]
fn what_is_missing_is_said() {
    let none = Heavy::new(None, PathBuf::from("/proc"));
    assert!(none.show("n".into(), NOW).is_err());

    let r = Records::new("heavy-missing");
    r.appeared("g1", NOW - HOUR, "heavy-1.scope");
    r.ended("g1", NOW - 10 * 60_000, "success", 0);
    let shown = r.heavy().show("n".into(), NOW).unwrap();
    assert_eq!(shown.day.done, 1);
    assert_eq!(shown.hours.len(), 1);
    assert_eq!(
        shown.hours[0].tally.longest_wait_ms, None,
        "no claims, no waits"
    );
    assert!(
        shown
            .not_read
            .as_deref()
            .is_some_and(|w| w.starts_with("claims.jsonl")),
        "{:?}",
        shown.not_read
    );
}

/// An end the meter could not read is counted apart, not as done, and the
/// answer says so.
#[test]
fn an_end_not_read_is_not_done() {
    let r = Records::new("heavy-unread-end");
    r.add_text("claims.jsonl", "");
    r.appeared("g1", NOW - HOUR, "heavy-1.scope");
    r.add(
        "groups.jsonl",
        json!({"event": "ended", "v": 1, "group": "g1", "at": NOW - 30 * 60_000,
               "noticed_at": NOW - 30 * 60_000, "last_sample_at": null,
               "ending": {"not_measured": "the unit was gone"}}),
    );
    let shown = r.heavy().show("n".into(), NOW).unwrap();
    assert_eq!((shown.day.done, shown.day.end_not_read), (0, 1));
    assert_eq!(shown.week.end_not_read, 1);
    assert_eq!(shown.hours[0].tally.end_not_read, 1);
    assert!(
        shown
            .not_read
            .as_deref()
            .is_some_and(|w| w.contains("1 job's end this week could not be read")),
        "{:?}",
        shown.not_read
    );
}

/// A meter start keeps running only the jobs it goes on with: one whose
/// end was never written is not running for good, and an end written
/// after the start for one gone in the gap is still counted.
#[test]
fn a_meter_start_trims_what_runs() {
    let r = Records::new("heavy-started");
    r.add_text("claims.jsonl", "");
    let heavy = r.heavy();
    r.appeared("g1", NOW - 3 * HOUR, "g1.scope");
    r.appeared("g2", NOW - 3 * HOUR, "g2.scope");
    r.appeared("g3", NOW - 3 * HOUR, "g3.scope");
    assert_eq!(heavy.show("n".into(), NOW).unwrap().running, 3);

    // The node was down; g2 goes on, g1 and g3 ended in the gap, and the
    // meter writes g1's end once it has asked the journal.
    r.started(NOW - 2 * HOUR, &["g2"]);
    let shown = heavy.show("n".into(), NOW).unwrap();
    assert_eq!(shown.running, 1, "only what the start goes on with");
    // Another start before g1's end is written: g1 is still gone.
    r.started(NOW - 90 * 60_000, &["g2"]);
    assert_eq!(heavy.show("n".into(), NOW).unwrap().running, 1);
    r.ended("g1", NOW - 2 * HOUR - 60_000, "success", 0);
    let shown = heavy.show("n".into(), NOW).unwrap();
    assert_eq!((shown.running, shown.day.done), (1, 1), "g1's end counted");

    // Read in one go, the same.
    let shown = r.heavy().show("n".into(), NOW).unwrap();
    assert_eq!((shown.running, shown.day.done), (1, 1));
}

/// Halving steps over a line with no time (garbled, or `"at":null`) to the
/// next that has one, rather than taking it for an old line and passing
/// over the week's.
#[test]
fn a_garbled_line_does_not_mislead_the_halving() {
    let r = Records::new("heavy-garbled");
    r.add_text("claims.jsonl", "");
    let mut old = String::new();
    for n in 0..6_000u64 {
        let at = NOW - 400 * DAY + n * 1_000;
        old += &format!(
            "{{\"event\":\"appeared\",\"v\":1,\"group\":\"o{n}\",\"at\":{at},\"path\":\"{SLICE}/o{n}.scope\",\"unit\":\"o{n}.scope\",\"uid\":1000,\"cadence\":\"job\",\"found\":\"event\"}}\n"
        );
    }
    r.add_text("groups.jsonl", &old);
    // This week: a job, then lines with no time making up most of the
    // file, so the halving lands among them, then another job.
    r.job(1, NOW - 2 * DAY, 0, NOW - 2 * DAY + HOUR, "success", 0);
    let mut garbled = String::new();
    for n in 0..20_000u64 {
        garbled += &match n % 2 {
            0 => format!("{{\"event\":\"started\",\"at\":null,\"filler\":\"{n:0>40}\"}}\n"),
            _ => format!("garbled \u{fffd} line {n:0>60}\n"),
        };
    }
    r.add_text("groups.jsonl", &garbled);
    r.job(2, NOW - DAY, 0, NOW - DAY + HOUR, "success", 0);
    let shown = r.heavy().show("n".into(), NOW).unwrap();
    assert_eq!(shown.week.done, 2, "the job before the garbled lines too");
}

/// A file replaced in place by one of the same size, or cut short and
/// grown past where it was read, is read afresh.
#[test]
fn a_replaced_or_regrown_file_is_read_afresh() {
    let r = Records::new("heavy-replaced");
    r.add_text("claims.jsonl", "");
    let heavy = r.heavy();
    let groups = r.dir.join("groups.jsonl");
    r.appeared("g1", NOW - 2 * HOUR, "heavy-1.scope");
    r.ended("g1", NOW - HOUR, "success", 0);
    assert_eq!(heavy.show("n".into(), NOW).unwrap().day.done, 1);

    // The same size, the same file, other lines.
    let before = std::fs::read_to_string(&groups).unwrap();
    let after = before.replace("g1", "g9").replace("success", "timeout");
    assert_eq!(before.len(), after.len());
    std::fs::write(&groups, &after).unwrap();
    let shown = heavy.show("n".into(), NOW).unwrap();
    assert_eq!((shown.day.done, shown.day.failed), (0, 1), "read afresh");

    // Cut short and grown again past where it was read.
    std::fs::write(&groups, "").unwrap();
    assert_eq!(heavy.show("n".into(), NOW).unwrap().day.failed, 0);
    for n in 0..4 {
        let g = format!("n{n}");
        r.appeared(&g, NOW - 2 * HOUR - n * 60_000, &format!("{g}.scope"));
        r.ended(&g, NOW - HOUR, "success", 0);
    }
    let shown = heavy.show("n".into(), NOW).unwrap();
    assert_eq!((shown.day.done, shown.day.failed), (4, 0));

    // And one cut short and regrown without a read between.
    std::fs::write(&groups, "").unwrap();
    for n in 0..6 {
        let g = format!("m{n}");
        r.appeared(&g, NOW - 3 * HOUR - n * 60_000, &format!("{g}.scope"));
        r.ended(&g, NOW - HOUR, "exit-code", 0);
    }
    let shown = heavy.show("n".into(), NOW).unwrap();
    assert_eq!((shown.day.done, shown.day.failed), (0, 6));
}

/// Host's jobs and requests count as heavy's do, in one record of both.
#[test]
fn jobs_of_both_slices_are_counted_together() {
    let r = Records::new("heavy-both");
    r.job(1, NOW - 3 * HOUR, 1_000, NOW - 2 * HOUR, "success", 0);
    let host = |claim: &str, at: u64, pid: u32| r.asked_of("host", claim, at, pid, BOOT);
    let (at, unit) = (NOW - 3 * HOUR, "host-killed.scope");
    host("killed", at, 201);
    r.granted("killed", at + 90_000, unit);
    r.appeared("gh1", at + 90_000, unit);
    r.ended("gh1", NOW - 2 * HOUR, "oom-kill", 1);
    // One of each runs, and one of each waits.
    r.appeared("g2", NOW - HOUR, "heavy-2.scope");
    host("runs", NOW - HOUR, 202);
    r.granted("runs", NOW - HOUR, "host-runs.scope");
    r.appeared("gh2", NOW - HOUR, "host-runs.scope");
    r.asked("c3", NOW - 60_000, 103, BOOT);
    r.runs(103);
    host("waits", NOW - 120_000, 203);
    r.runs(203);
    // And one of Host's whose process is gone.
    host("gone", NOW - 180_000, 204);
    // systemd says nothing of a command's exit: Host's claim does, whether
    // it is written before the group's end or after.
    let exited = |claim: &str, exit: i32| {
        r.add(
            "claims.jsonl",
            json!({"event": "released", "v": 1, "boot_id": BOOT, "claim": claim,
                   "at": NOW - HOUR, "lost": 0, "exit": exit, "ended_by": "self"}),
        )
    };
    for (claim, exit) in [("red", 101), ("green", 0)] {
        let unit = format!("host-{claim}.scope");
        host(claim, at, 205);
        r.granted(claim, at, &unit);
        r.appeared(claim, at, &unit);
        exited(claim, exit);
        r.ended(claim, NOW - HOUR, "success", 0);
    }
    exited("killed", 137);

    let shown = r.heavy().show("n".into(), NOW).unwrap();
    assert_eq!((shown.running, shown.waiting), (2, 2));
    assert_eq!(shown.waiting_longest_ms, Some(120_000));
    let day = HeavyTally {
        done: 2,
        failed: 1,
        stopped_for_memory: 1,
        end_not_read: 0,
        longest_wait_ms: Some(90_000),
    };
    assert_eq!(shown.day, day);

    let heavy = r.heavy();
    host("late", at, 206);
    r.granted("late", at, "host-late.scope");
    r.appeared("late", at, "host-late.scope");
    r.ended("late", NOW - HOUR, "success", 0);
    assert_eq!(heavy.show("n".into(), NOW).unwrap().day.done, 3);
    exited("late", 2);
    let day = heavy.show("n".into(), NOW).unwrap().day;
    assert_eq!((day.done, day.failed), (2, 2));
}

/// A request Host refused no longer waits, and a claims line that cannot be
/// read is told, once, for as long as the week holds it.
#[test]
fn a_refused_request_of_hosts_does_not_wait_and_unread_lines_are_counted() {
    let r = Records::new("heavy-host-claims");
    r.job(1, NOW - HOUR, 60_000, NOW - HOUR / 2, "success", 0);
    let heavy = r.heavy();
    let before = heavy.show("n".into(), NOW).unwrap();
    assert_eq!(before.not_read, None);
    let at = NOW - 1000;
    r.runs(1);
    r.add_text(
        "claims.jsonl",
        &format!(
            concat!(
                r#"{{"event":"asked","v":1,"boot_id":"{boot}","claim":"h","at":{at},"lost":0,"by":"host","how":"run","pid":1,"program":"p","user":{{"uid":1,"name":null}},"project_folder":"/p","session":{{"not_measured":"none"}},"within":null,"priority":null,"declared":{{"wsl_memory":null,"windows_memory":null,"gpu":null}},"applied":{{"wsl_memory":1,"windows_memory":0,"gpu":null}},"settings":{{"gpu_lock":{{"headroom":1,"passes_max":1}}}}}}"#,
                "\n",
                r#"{{"event":"changed","v":1,"boot_id":"{boot}","claim":"h","at":{at},"lost":0}}"#,
                "\n",
                r#"{{"event":"refused","v":1,"boot_id":"{boot}","claim":"h","at":{at},"lost":0,"why":"asker_gone"}}"#,
                "\n",
                r#"{{"event":"waited","v":1,"boot_id":"{boot}","cla"#,
                "\n"
            ),
            boot = BOOT,
            at = at
        ),
    );
    let after = heavy.show("n".into(), NOW).unwrap();
    let unread = Some("claims.jsonl: 1 line could not be read".to_owned());
    assert_eq!(after.not_read, unread);
    assert_eq!((after.waiting, &after.week), (0, &before.week));
    assert_eq!(heavy.show("n".into(), NOW).unwrap().not_read, unread);
    let later = heavy.show("n".into(), NOW + 9 * DAY).unwrap();
    assert_eq!(later.not_read, None);
}
