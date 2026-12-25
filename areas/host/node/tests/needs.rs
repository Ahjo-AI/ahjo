//! What Host gives a job, from what it declared and from a record a test
//! writes.
#![cfg(target_os = "linux")]

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use ahjo_admission::{CardNeed, Needs, Settings};
use ahjo_host::admission::{Admission, Ages, Asker};
use ahjo_host::meter::hours;
use ahjo_host_contract::claims::{self, FigureFrom, GpuNeed};
use ahjo_host_contract::record::{Measured, UserRef};
use serde_json::{Value, json};

const GIB: u64 = 1 << 30;
const NOW: u64 = 1_800_000_000_000;
const DAY: u64 = 24 * 3_600_000;

struct Machine {
    dir: PathBuf,
    host: Admission,
}

/// A job of heavy's that ended, in GiB.
#[derive(Clone, Copy)]
struct Past {
    at: u64,
    lasted_ms: u64,
    folder: &'static str,
    program: &'static str,
    /// The most between samples, and in the one sample.
    held_peak: Option<u64>,
    held: u64,
    swap: u64,
    mapped: u64,
    touched: u64,
    ceiling_hits: u64,
    oom_kills: u64,
}

const PAST: Past = Past {
    at: NOW,
    lasted_ms: 60_000,
    folder: "/w/x",
    program: "cargo",
    held_peak: None,
    held: 1,
    swap: 0,
    mapped: 0,
    touched: 8,
    ceiling_hits: 0,
    oom_kills: 0,
};

impl Machine {
    fn new(label: &str) -> Machine {
        let dir = ahjo_testkit::fresh_dir(&format!("needs-{label}"));
        std::fs::create_dir_all(dir.join("cgroup/jobs.slice")).unwrap();
        let events = dir.join("cgroup/jobs.slice/cgroup.events");
        std::fs::write(events, "populated 0\n").unwrap();
        std::fs::create_dir(dir.join("record")).unwrap();
        let host = Admission {
            folder: dir.join("state"),
            record: dir.join("record/claims.jsonl"),
            cgroups: dir.join("cgroup"),
            job_slice: "jobs.slice".into(),
            proc: "/proc".into(),
            limits: Settings {
                pool: 16 * GIB,
                wsl_total: 31 * GIB,
                wsl_floor: 8 * GIB,
                windows_floor: 4 * GIB,
                windows_ramp_ms: 1,
                all_core_jobs: 2,
                card_headroom: GIB / 2,
                front_after_ms: 1,
                repeated_within_ms: 1,
            },
            ages: Ages::default(),
            meter_tells_within: Duration::ZERO,
            look_every: Duration::from_secs(1),
            repeat_every: Duration::from_secs(1),
            tell: |why| eprintln!("{why}"),
        };
        host.create().unwrap();
        Machine { dir, host }
    }

    fn add(&self, file: &str, line: Value) {
        let path = self.dir.join("record").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut options = std::fs::File::options();
        let mut file = options.create(true).append(true).open(path).unwrap();
        writeln!(file, "{line}").unwrap();
    }

    fn ran(&self, name: &str, past: Past) {
        let Past { at, .. } = past;
        let line = |event: Value| {
            let mut line = json!({"v": 1, "boot_id": "b", "claim": name, "at": at, "lost": 0});
            let event = event.as_object().unwrap().clone();
            line.as_object_mut().unwrap().extend(event);
            line
        };
        let memory = json!({"wsl_memory": 8 * GIB, "windows_memory": 0, "gpu": null});
        let settings = json!({"heavy": {"pool": 1, "slots": 2, "wsl_floor": 1, "windows_floor": 1,
            "windows_ramp_ms": 1, "front_after_ms": null, "gives_up_after_ms": null}});
        let asked = json!({"event": "asked", "by": "heavy", "how": "run", "pid": 7,
            "program": past.program, "user": {"uid": 1000, "name": null},
            "project_folder": past.folder, "session": {"not_measured": "a test"},
            "within": null, "priority": null, "declared": memory, "applied": memory,
            "settings": settings});
        let readings = json!({"heavy": {"pool_used": 0, "pool_pending": 0, "wsl_available": 0,
            "windows_available": 0, "windows_ramping": 0}});
        let unit = format!("heavy-{name}.scope");
        let granted = json!({"event": "granted", "unit": unit, "readings": readings});
        self.add("claims.jsonl", line(asked));
        self.add("claims.jsonl", line(granted));
        let group = format!("g-{name}");
        self.add(
            "groups.jsonl",
            json!({"event": "appeared", "v": 1, "group": group, "at": at, "unit": unit,
                   "path": format!("jobs.slice/{unit}"), "uid": 1000, "cadence": "job",
                   "found": "event"}),
        );
        let ended_at = at + past.lasted_ms;
        self.add(
            "groups.jsonl",
            json!({"event": "ended", "v": 1, "group": group, "at": ended_at,
                   "noticed_at": ended_at, "last_sample_at": at,
                   "held_peak": past.held_peak.map(|gib| gib * GIB),
                   "ending": {"not_measured": "a test"}}),
        );
        self.add(
            &format!("series/{}.jsonl", hours::day(at)),
            json!({"v": 1, "group": group, "t": at, "current": 0,
                   "memory_peak": past.touched * GIB, "anon": past.held * GIB, "shmem": 0,
                   "kernel": 0, "file": 0, "file_mapped": past.mapped * GIB,
                   "swap": past.swap * GIB, "swap_peak": 0, "ceiling": null,
                   "ceiling_hits": past.ceiling_hits, "oom_kills": past.oom_kills, "refaults_file": 0,
                   "major_faults": 0, "mem_pressure_some_us": 0, "mem_pressure_full_us": 0,
                   "io_pressure_some_us": 0, "cpu_usec": 1, "pids": 1}),
        );
    }

    fn gives(&self, folder: &str, declared: claims::Needs) -> Needs {
        self.host.needs(&asker(Some(folder), declared)).0
    }

    /// The memory given to a job of `cargo` in `folder` that says nothing.
    fn holds(&self, folder: &str) -> u64 {
        self.gives(folder, NOTHING).hold
    }

    fn estimates(&self) -> PathBuf {
        self.dir.join("state/estimates.json")
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

const NOTHING: claims::Needs = claims::Needs {
    wsl_memory: None,
    wsl_ceiling: None,
    windows_memory: None,
    gpu: None,
    all_cores: false,
};

fn asker(folder: Option<&str>, declared: claims::Needs) -> Asker {
    Asker {
        program: Measured::Value("cargo".into()),
        user: UserRef {
            uid: 1000,
            name: None,
        },
        project_folder: folder
            .map_or_else(|| Measured::not("a test"), |f| Measured::Value(f.into())),
        session: Measured::not("a test"),
        within: None,
        kind: None,
        declared,
    }
}

#[test]
fn a_windows_program_needs_of_windows_what_it_declares_or_the_cautious_most() {
    let machine = Machine::new("windows");
    let gives = |program: &str, declared| {
        let asker = Asker {
            program: Measured::Value(program.into()),
            ..asker(Some("/w/x"), declared)
        };
        let (needs, from) = machine.host.needs(&asker);
        (needs.windows / GIB, from.windows_memory)
    };
    let memory = claims::Needs {
        wsl_ceiling: Some(9 * GIB),
        ..NOTHING
    };
    let hold = claims::Needs {
        wsl_memory: Some(3 * GIB),
        ..NOTHING
    };
    let both = claims::Needs {
        windows_memory: Some(5 * GIB),
        ..memory.clone()
    };
    for program in ["cargo.exe", "CARGO.EXE"] {
        assert_eq!(gives(program, NOTHING), (8, FigureFrom::Default));
        assert_eq!(gives(program, memory.clone()), (9, FigureFrom::Declared));
        assert_eq!(gives(program, hold.clone()), (3, FigureFrom::Declared));
        assert_eq!(gives(program, both.clone()), (5, FigureFrom::Declared));
    }
    assert_eq!(gives("cargo", NOTHING), (0, FigureFrom::Default));
    assert_eq!(gives("cargo", memory), (0, FigureFrom::Default));
    assert_eq!(gives("cargo", both), (5, FigureFrom::Declared));

    // Past ones held almost nothing in WSL, which tells nothing of Windows.
    for n in 0..5 {
        machine.ran(
            &format!("past-{n}"),
            Past {
                program: "cargo.exe",
                held: 0,
                ..PAST
            },
        );
    }
    machine.host.make_estimates().unwrap();
    assert_eq!(gives("cargo.exe", NOTHING), (8, FigureFrom::Default));
}

#[test]
fn a_job_nobody_knows_is_given_what_it_declares_or_the_cautious_most() {
    let machine = Machine::new("declared");
    let memory = |needs: Needs| (needs.hold / GIB, needs.ceiling / GIB);
    let gives = |declared| machine.gives("/w/x", declared);
    assert_eq!(memory(gives(NOTHING)), (16, 16));
    let card = claims::Needs {
        gpu: Some(GpuNeed::Memory(5 * GIB)),
        ..NOTHING
    };
    assert_eq!(memory(gives(card.clone())), (11, 11));
    assert_eq!(gives(card).card, Some(CardNeed::Memory(5 * GIB)));
    let hold = claims::Needs {
        wsl_memory: Some(3 * GIB),
        windows_memory: Some(2 * GIB),
        all_cores: true,
        ..NOTHING
    };
    assert_eq!(memory(gives(hold.clone())), (3, 3));
    let needs = gives(hold.clone());
    assert_eq!((needs.windows, needs.all_cores), (2 * GIB, true));
    let both = claims::Needs {
        wsl_ceiling: Some(12 * GIB),
        ..hold
    };
    assert_eq!(memory(gives(both)), (3, 12));
    let ceiling = claims::Needs {
        wsl_ceiling: Some(6 * GIB),
        ..NOTHING
    };
    assert_eq!(memory(gives(ceiling)), (6, 6));
}

#[test]
fn a_kind_is_given_the_most_any_of_its_jobs_held_and_a_quarter_more() {
    let machine = Machine::new("kinds");
    // Long ago, in a worktree, and seen between two samples: 2 held, and
    // beside it 1 in swap and 1 mapped.
    let most = Past {
        at: NOW - 40 * DAY,
        folder: "/w/x-worktrees/y",
        held_peak: Some(2),
        swap: 1,
        mapped: 1,
        ..PAST
    };
    machine.ran("most", most);
    for n in 0..12 {
        machine.ran(&format!("x{n}"), PAST);
    }
    let in_ = |folder| Past { folder, ..PAST };
    for n in 0..2 {
        machine.ran(&format!("few{n}"), in_("/w/few"));
    }
    for n in 0..3 {
        let short = Past {
            lasted_ms: 5_000,
            touched: 3,
            ..in_("/w/short")
        };
        machine.ran(&format!("short{n}"), short);
        let cached = Past {
            ceiling_hits: 1,
            ..in_("/w/cached")
        };
        machine.ran(&format!("cached{n}"), cached);
        let full = Past {
            held: 7,
            ceiling_hits: 1,
            ..in_("/w/full")
        };
        machine.ran(&format!("full{n}"), full);
        let killed = Past {
            oom_kills: 1,
            ..in_("/w/killed")
        };
        machine.ran(&format!("killed{n}"), killed);
        let other = Past {
            program: "node",
            ..in_("/w/node")
        };
        machine.ran(&format!("other{n}"), other);
    }
    machine.host.make_estimates().unwrap();
    assert_eq!(machine.holds("/w/x"), 5 * GIB);
    assert_eq!(machine.holds("/w/x/.claude/worktrees/z"), 5 * GIB);
    assert_eq!(machine.gives("/w/x", NOTHING).ceiling, 16 * GIB);
    assert_eq!(machine.holds("/w/few"), 16 * GIB, "too few");
    assert_eq!(machine.holds("/w/node"), 16 * GIB, "another program");
    assert_eq!(machine.holds("/w/new"), 16 * GIB, "no history");
    let (nowhere, _) = machine.host.needs(&asker(None, NOTHING));
    assert_eq!(nowhere.hold, 16 * GIB);
    // Judged by all they touched, and by their ceiling unless only file
    // cache filled it.
    assert_eq!(machine.holds("/w/short"), 3 * GIB + 3 * GIB / 4);
    assert_eq!(machine.holds("/w/cached"), GIB + GIB / 4);
    assert_eq!(machine.holds("/w/full"), 10 * GIB);
    assert_eq!(machine.holds("/w/killed"), 10 * GIB);

    let declared = |hold, ceiling| {
        let needs = claims::Needs {
            wsl_memory: hold,
            wsl_ceiling: ceiling,
            ..NOTHING
        };
        machine.gives("/w/x", needs).hold
    };
    assert_eq!(declared(None, Some(4 * GIB)), 4 * GIB, "never more");
    assert_eq!(declared(None, Some(8 * GIB)), 5 * GIB);
    assert_eq!(declared(Some(GIB), Some(8 * GIB)), GIB);
}

/// Three small jobs behind `env` say nothing of the build behind the next.
#[test]
fn a_launcher_or_a_shell_is_no_kind() {
    let machine = Machine::new("launcher");
    for program in ["env", "bash", "taskset", "make"] {
        for n in 0..3 {
            let past = Past { program, ..PAST };
            machine.ran(&format!("{program}{n}"), past);
        }
    }
    machine.host.make_estimates().unwrap();
    let declared = claims::Needs {
        wsl_ceiling: Some(9 * GIB),
        ..NOTHING
    };
    let holds = |program: &str| {
        let asker = Asker {
            program: Measured::Value(program.into()),
            ..asker(Some("/w/x"), declared.clone())
        };
        machine.host.needs(&asker).0.hold
    };
    assert_eq!(holds("env"), 9 * GIB);
    assert_eq!(holds("bash"), 9 * GIB);
    assert_eq!(holds("taskset"), 9 * GIB);
    assert_eq!(holds("make"), GIB + GIB / 4, "a kind of its own");
}

#[test]
fn lost_or_broken_estimates_are_made_again_and_cost_no_more_than_the_default() {
    let machine = Machine::new("lost");
    for n in 0..3 {
        machine.ran(&format!("x{n}"), PAST);
    }
    let known = GIB + GIB / 4;
    let is_made_again = || {
        assert_eq!(machine.holds("/w/x"), 16 * GIB);
        machine.host.make_estimates().unwrap();
        assert_eq!(machine.holds("/w/x"), known);
    };
    is_made_again();
    let whole = std::fs::read_to_string(machine.estimates()).unwrap();
    std::fs::remove_file(machine.estimates()).unwrap();
    is_made_again();
    let half = &whole[..whole.len() / 2];
    let newer = whole.replace("\"version\":2", "\"version\":3");
    let partial = whole.replace("true", "false");
    for broken in ["", half, &newer, &partial] {
        std::fs::write(machine.estimates(), broken).unwrap();
        is_made_again();
        // No job of the record counts twice.
        assert_eq!(std::fs::read_to_string(machine.estimates()).unwrap(), whole);
    }

    // Whoever makes it, it is made whole.
    std::fs::remove_file(machine.estimates()).unwrap();
    std::thread::scope(|threads| {
        for _ in 0..8 {
            threads.spawn(|| machine.host.make_estimates().unwrap());
        }
    });
    assert_eq!(std::fs::read_to_string(machine.estimates()).unwrap(), whole);

    // A day that is gone takes only its own samples along.
    let day = format!("record/series/{}.jsonl", hours::day(NOW - DAY));
    machine.ran(
        "gone",
        Past {
            at: NOW - DAY,
            ..PAST
        },
    );
    std::fs::remove_file(machine.dir.join(day)).unwrap();
    std::fs::remove_file(machine.estimates()).unwrap();
    is_made_again();
}

#[test]
fn a_record_that_lacks_jobs_makes_no_whole_estimates() {
    let machine = Machine::new("lacks");
    for n in 0..3 {
        machine.ran(&format!("x{n}"), PAST);
    }
    let record = |file: &str| machine.dir.join("record").join(file);
    for file in ["groups.jsonl", "claims.jsonl"] {
        let whole = std::fs::read(record(file)).unwrap();
        std::fs::remove_file(record(file)).unwrap();
        machine.host.make_estimates().unwrap();
        assert_eq!(machine.holds("/w/x"), 16 * GIB, "without {file}");

        // Packed, and cut short.
        let packed = record(&format!("{file}.gz"));
        let out = std::fs::File::create(&packed).unwrap();
        let mut out = flate2::write::GzEncoder::new(out, flate2::Compression::none());
        out.write_all(&whole).unwrap();
        let out = out.finish().unwrap();
        out.set_len(out.metadata().unwrap().len() - 20).unwrap();
        machine.host.make_estimates().unwrap();
        assert_eq!(machine.holds("/w/x"), 16 * GIB, "half of {file}");

        std::fs::remove_file(packed).unwrap();
        std::fs::write(record(file), whole).unwrap();
    }
    machine.host.make_estimates().unwrap();
    assert_eq!(machine.holds("/w/x"), GIB + GIB / 4);
}

/// Host's jobs on a machine whose meter does not run: what their starters saw
/// is all there is.
#[test]
fn jobs_their_starters_measured_make_whole_estimates_without_their_groups() {
    let hosts = |machine: &Machine, name: &str, end: Option<Value>| {
        machine.ran(name, PAST);
        let file = machine.dir.join("record/claims.jsonl");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace(r#""by":"heavy""#, r#""by":"host""#)).unwrap();
        if let Some(end) = end {
            let mut line = json!({"v": 1, "boot_id": "b", "claim": name, "at": NOW + 60_000,
                "lost": 0, "event": "released", "exit": null});
            let end = end.as_object().unwrap().clone();
            line.as_object_mut().unwrap().extend(end);
            machine.add("claims.jsonl", line);
        }
    };
    let measured = json!({"ended_by": "self", "measured": {"held": 2 * GIB, "touched": 8 * GIB,
        "swap_and_mapped": 2 * GIB, "hit_ceiling": false, "killed_for_memory": false}});
    for (label, other, holds) in [
        ("runs", None, 5 * GIB),
        ("unused", Some(json!({"ended_by": "not_started"})), 5 * GIB),
        ("unseen", Some(json!({"ended_by": "unknown"})), 16 * GIB),
    ] {
        let machine = Machine::new(label);
        for n in 0..3 {
            hosts(&machine, &format!("x{n}"), Some(measured.clone()));
        }
        hosts(&machine, "other", other);
        std::fs::remove_file(machine.dir.join("record/groups.jsonl")).unwrap();
        machine.host.make_estimates().unwrap();
        assert_eq!(machine.holds("/w/x"), holds, "{label}");
    }

    // With its group it is one job still, by the most of the two accounts.
    let machine = Machine::new("both");
    for n in 0..2 {
        hosts(&machine, &format!("x{n}"), Some(measured.clone()));
    }
    machine.host.make_estimates().unwrap();
    assert_eq!(machine.holds("/w/x"), 16 * GIB, "two are too few");
    std::fs::remove_file(machine.estimates()).unwrap();
    hosts(&machine, "x2", Some(measured));
    machine.host.make_estimates().unwrap();
    assert_eq!(machine.holds("/w/x"), 5 * GIB);
}

/// A machine whose meter does not run has no such file, at each job anew.
#[test]
fn a_part_of_the_record_that_is_not_there_is_told_once() {
    static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut machine = Machine::new("told");
    machine.host.tell = |words| TOLD.lock().unwrap().push(words.to_owned());
    let times = || {
        let told = TOLD.lock().unwrap();
        told.iter()
            .filter(|told| told.contains("groups.jsonl"))
            .count()
    };
    let groups = machine.dir.join("record/groups.jsonl");
    for told in [1, 1] {
        machine.host.make_estimates().unwrap();
        assert_eq!(times(), told);
    }
    std::fs::write(&groups, "").unwrap();
    machine.host.make_estimates().unwrap();
    std::fs::remove_file(&groups).unwrap();
    std::fs::remove_file(machine.estimates()).unwrap();
    machine.host.make_estimates().unwrap();
    assert_eq!(times(), 2, "gone again");
}

/// The meter tells an end some time after it.
#[test]
fn stale_estimates_are_used_and_made_again_once_the_meter_has_told() {
    let mut machine = Machine::new("stale");
    for n in 0..3 {
        machine.ran(&format!("x{n}"), PAST);
    }
    machine.host.make_estimates().unwrap();
    machine.ran("unseen", Past { held: 2, ..PAST });
    let known = GIB + GIB / 4;
    machine.host.make_estimates().unwrap();
    assert_eq!(machine.holds("/w/x"), known, "nothing told of it");

    let file = machine.dir.join("state/ledger.json");
    let mut ledger: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let at = std::time::SystemTime::now();
    let unix = at.duration_since(std::time::UNIX_EPOCH).unwrap();
    ledger["unseen_end_at"] = (unix.as_millis() as u64).into();
    std::fs::write(&file, ledger.to_string()).unwrap();
    assert_eq!(machine.holds("/w/x"), known);
    let within = Duration::from_millis(200);
    machine.host.meter_tells_within = within;
    machine.host.make_estimates().unwrap();
    assert!(at.elapsed().unwrap() >= within - Duration::from_millis(1));
    assert_eq!(machine.holds("/w/x"), 2 * known);
}
