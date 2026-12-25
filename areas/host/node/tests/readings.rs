//! Host's readings of a machine that is made up: folders for the cgroup tree
//! and `/proc`, and shell scripts for the programs that are asked.
#![cfg(target_os = "linux")]

use std::os::fd::AsFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ahjo_admission::{CardNeed, Class, Limit, Needs, Settings};
use ahjo_host::admission::{
    Admission, Ages, Ask, AskWindows, Asker, Asks, Card, Grant, Group, Ledger, Outcome, Process,
    Program, Programs, Reader, Readings, Reads, Windows,
};
use ahjo_host_contract::claims::{self, ClaimEvent, ClaimLine, Refusal, WaitReason};
use ahjo_host_contract::record::{Measured, UserRef};

const GIB: u64 = 1 << 30;
const HOUR: Duration = Duration::from_secs(3600);
const SLICE: &str = "jobs.slice";

struct Machine {
    dir: PathBuf,
    host: Admission,
    programs: Programs,
}

impl Machine {
    /// 32 GiB in Windows with 12 free, 16 on the card with 14 free, 26 free
    /// in WSL and an empty pool.
    fn new(label: &str) -> Machine {
        let dir = ahjo_testkit::fresh_dir(&format!("readings-{label}"));
        std::fs::create_dir_all(dir.join("cgroup").join(SLICE)).unwrap();
        std::fs::write(dir.join("cgroup/cgroup.procs"), "").unwrap();
        let proc = dir.join("proc");
        std::fs::create_dir(&proc).unwrap();
        for name in ["self", "sys", &std::process::id().to_string()] {
            std::os::unix::fs::symlink(format!("/proc/{name}"), proc.join(name)).unwrap();
        }
        let program = |name: &str| Program {
            path: dir.join(name),
            folder: Some(dir.clone()),
            within: ahjo_testkit::timeout(Duration::from_secs(30)),
        };
        let hour = HOUR.as_millis() as u64;
        let machine = Machine {
            programs: Programs {
                windows: Some(program("windows")),
                card: Some(program("card")),
                fails_after: Duration::ZERO,
                windows_recent_for: Duration::ZERO,
                hand_back: vec![dir.join("hand-back").into()],
            },
            host: Admission {
                folder: dir.join("state"),
                record: dir.join("claims.jsonl"),
                cgroups: dir.join("cgroup"),
                job_slice: SLICE.into(),
                proc,
                limits: Settings {
                    pool: 16 * GIB,
                    wsl_total: 31 * GIB,
                    wsl_floor: 8 * GIB,
                    windows_floor: 4 * GIB,
                    windows_ramp_ms: hour,
                    all_core_jobs: 2,
                    card_headroom: GIB / 2,
                    front_after_ms: hour,
                    repeated_within_ms: hour,
                },
                ages: Ages {
                    windows: hour,
                    card: hour,
                    pool: hour,
                    wsl: hour,
                },
                meter_tells_within: Duration::ZERO,
                look_every: Duration::from_millis(1),
                repeat_every: HOUR,
                tell: |why| eprintln!("{why}"),
            },
            dir,
        };
        machine.write(
            "proc/meminfo",
            &format!(
                "MemTotal: {} kB\nMemFree: 1 kB\nMemAvailable: {} kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
                (31 * GIB) >> 10,
                (26 * GIB) >> 10
            ),
        );
        machine.slice(0, "anon 0\nshmem 0\nkernel 0\n");
        let (total, free) = ((32 * GIB) >> 10, (12 * GIB) >> 10);
        machine.script("windows", &format!("printf '{total} {free}\\r\\n'"));
        machine.script("card", "echo '16384, 14336'");
        machine.script("hand-back", "echo handed >> handed");
        machine.host.create().unwrap();
        machine
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
    }

    fn script(&self, name: &str, script: &str) {
        let text = format!("#!/bin/sh\ncd '{}'\n{script}\n", self.dir.display());
        ahjo_testkit::tmux::write_script(&self.dir.join(name), text);
    }

    fn text(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join(file)).unwrap_or_default()
    }

    fn slice(&self, populated: u8, stat: &str) {
        let slice = format!("cgroup/{SLICE}");
        self.write(
            &format!("{slice}/cgroup.events"),
            &format!("populated {populated}\n"),
        );
        self.write(&format!("{slice}/memory.stat"), stat);
    }

    fn ledger(&self) -> Ledger {
        self.host.show().unwrap().ledger
    }

    fn reader(&self) -> Reader<'_> {
        Reader::new(&self.host, self.programs.clone(), None)
    }

    fn read(&self) -> Readings {
        self.reader().read(&self.ledger(), ALL)
    }

    /// Asks and waits until there is an answer.
    fn asks(&self, claim: &str, needs: Needs) -> Outcome {
        let ask = ask(claim, needs);
        self.host.wait(ask, self.reader(), None).unwrap()
    }

    /// Asks, and is told to stop once it would wait.
    fn asks_once(&self, claim: &str, needs: Needs) -> Outcome {
        let (stop, _) = std::os::unix::net::UnixStream::pair().unwrap();
        let ask = ask(claim, needs);
        let reader = self.reader();
        self.host.wait(ask, reader, Some(stop.as_fd())).unwrap()
    }

    fn events(&self, claim: &str) -> Vec<ClaimEvent> {
        let text = self.text("claims.jsonl");
        let lines = text.lines().map(|line| serde_json::from_str(line).unwrap());
        lines
            .filter(|line: &ClaimLine| line.claim == claim)
            .map(|line| line.event)
            .collect()
    }

    fn waited_for(&self, claim: &str) -> Vec<WaitReason> {
        let events = self.events(claim).into_iter();
        events
            .filter_map(|event| match event {
                ClaimEvent::Waited { reason, .. } => Some(reason),
                _ => None,
            })
            .collect()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

const ALL: Asks = Asks {
    windows: AskWindows::Anew,
    card: true,
};

fn memory(gib: u64) -> Needs {
    Needs {
        hold: gib * GIB,
        ceiling: gib * GIB,
        windows: 0,
        card: None,
        all_cores: false,
    }
}

fn on_card() -> Needs {
    Needs {
        card: Some(CardNeed::Whole),
        ..memory(1)
    }
}

fn in_windows(gib: u64) -> Needs {
    Needs {
        windows: gib * GIB,
        ..memory(1)
    }
}

fn ask(claim: &str, needs: Needs) -> Ask {
    Ask {
        claim: claim.into(),
        class: Class::Agent,
        needs,
        from: None,
        unit: None,
        asker: Asker {
            program: Measured::Value("cargo".into()),
            user: UserRef {
                uid: 1000,
                name: None,
            },
            project_folder: Measured::not("a test"),
            session: Measured::not("a test"),
            within: None,
            kind: None,
            declared: claims::Needs {
                wsl_memory: None,
                wsl_ceiling: None,
                windows_memory: None,
                gpu: None,
                all_cores: false,
            },
        },
    }
}

fn grant(claim: &str) -> Grant {
    Grant {
        claim: claim.into(),
        class: Class::Agent,
        granted_at: 0,
        needs: memory(1),
        starter: Process {
            boot_id: "b".into(),
            pid: 1,
            started: 1,
        },
        unit: None,
        group: Some(Group {
            boot_id: "b".into(),
            path: format!("{SLICE}/{claim}.scope").into(),
            inode: 1,
        }),
    }
}

#[test]
fn everything_is_read_anew_with_wsl_last() {
    let machine = Machine::new("all");
    let mut reader = machine.reader();
    let read = reader.read(&machine.ledger(), ALL);
    let windows = read.windows.unwrap();
    let memory = Windows::Memory {
        total: 32 * GIB,
        available: 12 * GIB,
    };
    assert_eq!(windows.value, memory);
    let card = read.card.unwrap();
    let known = Card {
        total: 16 * GIB,
        free: 14 * GIB,
    };
    assert_eq!(card.value, known);
    let (pool, wsl) = (read.pool.unwrap(), read.wsl_available.unwrap());
    assert_eq!((pool.value.other, wsl.value), (0, 26 * GIB));
    assert!(windows.at <= card.at && card.at <= pool.at && pool.at <= wsl.at);

    machine.script("card", "echo '16384, 1024'");
    let card = reader.read(&machine.ledger(), ALL).card.unwrap();
    assert_eq!(card.value.free, GIB);
}

#[test]
fn a_group_that_does_not_answer_is_told_and_what_no_grant_holds_counts() {
    let machine = Machine::new("pool");
    let mut ledger = machine.ledger();
    ledger.granted = vec![grant("known"), grant("silent"), grant("planned")];
    ledger.granted[2].group = None;
    let known = format!("cgroup/{SLICE}/known.scope");
    std::fs::create_dir(machine.dir.join(&known)).unwrap();
    machine.write(
        &format!("{known}/memory.stat"),
        "anon 20\nshmem 5\nkernel 5\nfile 900\n",
    );
    let slice = |anon: u64| {
        let stat = format!("anon {anon}\nshmem 20\nkernel 700000000\nfile 5000\n");
        machine.slice(1, &stat);
    };
    slice(GIB);
    let pool = |ledger: &Ledger| {
        machine
            .reader()
            .read(ledger, ALL)
            .pool
            .map(|pool| pool.value)
    };
    let read = pool(&ledger).unwrap();
    let held = [("known".into(), Some(30)), ("silent".into(), None)];
    assert_eq!(read.held, held.into());
    // Without what the kernel keeps, of ended jobs for the most part.
    assert_eq!(read.other, GIB + 20 - 25);
    // So little is how the readings differ: it would keep out a job that
    // needs exactly what is left.
    slice(50 << 20);
    assert_eq!(pool(&ledger).unwrap().other, 0);

    // Only the kernel's own remains of ended jobs.
    machine.slice(0, "anon 0\nshmem 0\nkernel 700\nfile 5000\n");
    ledger.granted.clear();
    assert_eq!(pool(&ledger).unwrap().other, 0);
    machine.slice(1, "file 5000\n");
    assert_eq!(pool(&ledger), None);
    std::fs::remove_file(machine.dir.join("cgroup").join(SLICE).join("cgroup.events")).unwrap();
    assert_eq!(pool(&ledger), None);
}

/// It leaves another with its output open.
const LEAVES: &str = "sleep 3600 & echo $! > pid";

fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let last = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(30));
    while !is_so() {
        assert!(Instant::now() < last, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

impl Machine {
    /// What [`LEAVES`] left has ended.
    fn is_left_ended(&self) -> bool {
        let pid = self.text("pid");
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
        // One that nobody waits for stays, as a zombie.
        !pid.is_empty() && stat.map_or(true, |stat| stat.contains(") Z "))
    }
}

#[test]
fn each_reading_may_be_silent_by_itself() {
    let mut machine = Machine::new("silent");
    let hangs = format!("{LEAVES}; wait");
    let late = Duration::from_millis(50);
    let within = |program: &mut Option<Program>, within| program.as_mut().unwrap().within = within;
    let usual = machine.programs.card.as_ref().unwrap().within;

    machine.script("windows", &hangs);
    within(&mut machine.programs.windows, late);
    // On a busy machine its time can be over before it left another.
    until("a program that left another", || {
        let read = machine.read();
        assert_eq!(read.windows, None, "not the same as no Windows");
        assert!(read.card.is_some() && read.pool.is_some() && read.wsl_available.is_some());
        !machine.text("pid").is_empty()
    });
    until("what it left to end", || machine.is_left_ended());
    within(&mut machine.programs.windows, usual);
    machine.script("windows", "echo 100 50");

    machine.script("card", &hangs);
    within(&mut machine.programs.card, late);
    let mut reader = machine.reader();
    for _ in 0..6 {
        let read = reader.read(&machine.ledger(), ALL);
        assert_eq!((read.card, read.card_fails), (None, None));
        assert!(read.windows.is_some() && read.wsl_available.is_some());
    }

    std::fs::remove_file(machine.dir.join("proc/meminfo")).unwrap();
    let read = machine.read();
    assert!(read.wsl_available.is_none() && read.pool.is_some());
}

#[test]
fn what_a_program_left_is_not_waited_for_and_ends_with_it() {
    let machine = Machine::new("left");
    machine.script("card", &format!("{LEAVES}; echo '16384, 14336'"));
    assert!(machine.read().card.is_some());
    until("what it left to end", || machine.is_left_ended());
}

#[test]
fn being_told_to_stop_ends_a_reading() {
    let mut machine = Machine::new("stop");
    machine.script("windows", "echo asked > asked; exec sleep 3600");
    machine.programs.windows.as_mut().unwrap().within = HOUR;
    let (stop, other) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(other);
    let mut reader = Reader::new(&machine.host, machine.programs.clone(), Some(stop.as_fd()));
    assert_eq!(reader.read(&machine.ledger(), ALL).windows, None);
}

#[test]
fn windows_that_cannot_be_asked_holds_up_only_who_needs_it() {
    let mut machine = Machine::new("absent");
    for program in [Some("/no/such/program"), None] {
        let windows = program.map(|path| Program {
            path: path.into(),
            folder: None,
            within: HOUR,
        });
        machine.programs.windows = windows;
        machine.programs.fails_after = HOUR;
        assert_eq!(machine.read().windows.unwrap().value, Windows::Absent);
    }
    assert_eq!(machine.asks("build", memory(4)), Outcome::Granted);
    assert_eq!(machine.asks_once("editor", in_windows(1)), Outcome::Stopped);
    assert_eq!(machine.waited_for("editor"), [WaitReason::WindowsSilent]);
    assert_eq!(machine.text("handed"), "");
}

#[test]
fn windows_that_fails_keeps_its_floor_until_it_failed_again_and_again() {
    let mut machine = Machine::new("fails");
    let fails = "echo asked >> asked; echo 'no interop' >&2; exit 1";
    machine.script("windows", fails);
    assert_eq!(machine.asks_once("once", memory(4)), Outcome::Stopped);
    assert_eq!(machine.waited_for("once"), [WaitReason::WindowsSilent]);
    std::fs::remove_file(machine.dir.join("asked")).unwrap();
    assert_eq!(machine.asks("build", memory(4)), Outcome::Granted);
    assert_eq!(machine.text("asked").lines().count(), 5);

    // An answer between begins anew; one that does not come does not.
    let read = |reader: &mut Reader| {
        let read = reader.read(&machine.ledger(), ALL).windows;
        read.map(|read| read.value)
    };
    let mut reader = machine.reader();
    assert!((0..4).all(|_| read(&mut reader).is_none()));
    machine.script("windows", "echo 100 50");
    assert!(matches!(read(&mut reader), Some(Windows::Memory { .. })));
    for script in ["echo what", "echo 1 2", "true", fails] {
        machine.script("windows", script);
        assert_eq!(read(&mut reader), None, "{script}");
    }
    assert_eq!(read(&mut reader), Some(Windows::Absent));
    machine.programs.fails_after = HOUR;
    let mut reader = machine.reader();
    assert!((0..9).all(|_| reader.read(&machine.ledger(), ALL).windows.is_none()));
}

#[test]
fn windows_that_is_late_holds_up_everyone() {
    let mut machine = Machine::new("late");
    machine.script("windows", "exec sleep 3600");
    machine.programs.windows.as_mut().unwrap().within = Duration::from_millis(50);
    assert_eq!(machine.asks_once("build", memory(4)), Outcome::Stopped);
    assert_eq!(machine.waited_for("build"), [WaitReason::WindowsSilent]);
}

#[test]
fn a_windows_need_above_what_it_has_less_its_floor_is_refused() {
    let machine = Machine::new("never");
    assert_eq!(machine.asks_once("most", in_windows(28)), Outcome::Stopped);
    let Outcome::Refused(short, _) = machine.asks("over", in_windows(29)) else {
        panic!("it was not refused");
    };
    let numbers = (short.limit, short.needed, short.available);
    let expected = (Limit::WindowsFloor, 29 * GIB, Some(28 * GIB));
    assert_eq!(numbers, expected);
    assert!(matches!(
        machine.events("over").last(),
        Some(ClaimEvent::Refused {
            why: Refusal::AboveMachineLimit,
            ..
        })
    ));
}

/// The cache is given back, and Windows has the memory some looks later.
#[test]
fn the_cache_is_handed_back_once_for_a_request_that_waits_for_windows() {
    let machine = Machine::new("hand-back");
    machine.script(
        "windows",
        "free=5; if [ -e handed ]; then echo . >> looks; fi
         [ \"$(wc -l < looks 2>/dev/null || echo 0)\" -lt 4 ] || free=20
         echo \"$((32 << 20)) $((free << 20))\"",
    );
    assert_eq!(machine.asks("editor", in_windows(8)), Outcome::Granted);
    assert_eq!(machine.text("handed"), "handed\n");
    assert_eq!(machine.waited_for("editor"), [WaitReason::WindowsFloor]);

    // Not for one that waits for the pool.
    let machine = Machine::new("no-hand-back");
    assert_eq!(machine.asks("all", memory(16)), Outcome::Granted);
    assert_eq!(machine.asks_once("next", in_windows(20)), Outcome::Stopped);
    assert_eq!(machine.waited_for("next"), [WaitReason::Pool]);
    assert_eq!(machine.text("handed"), "");
}

#[test]
fn one_hand_back_runs_at_a_time_whoever_waits() {
    let machine = Machine::new("one-hand-back");
    machine.script(
        "hand-back",
        "echo handed >> handed; while [ ! -e go ] && [ -d state ]; do sleep 0.01; done",
    );
    let waits = |claim| {
        assert_eq!(machine.asks_once(claim, in_windows(9)), Outcome::Stopped);
        assert_eq!(machine.waited_for(claim), [WaitReason::WindowsFloor]);
    };
    // It outlives the one that started it.
    waits("first");
    until("the first to run", || !machine.text("handed").is_empty());
    waits("second");
    waits("third");
    machine.write("go", "");
    let lock = std::fs::File::open(machine.dir.join("state/hand-back.lock")).unwrap();
    until("the first to end", || lock.try_lock().is_ok());
    lock.unlock().unwrap();
    waits("fourth");
    until("the next to run", || {
        machine.text("handed").lines().count() > 1
    });
    until("the next to end", || lock.try_lock().is_ok());
    assert_eq!(machine.text("handed"), "handed\nhanded\n");
}

#[test]
fn the_card_is_asked_only_where_somebody_needs_it() {
    let machine = Machine::new("asked");
    machine.script("card", "echo asked >> asked; echo '16384, 14336'");
    assert_eq!(machine.asks("build", memory(1)), Outcome::Granted);
    assert_eq!(machine.text("asked"), "");
    assert_eq!(machine.asks("render", on_card()), Outcome::Granted);
    assert_eq!(machine.text("asked").lines().count(), 1);
    assert_eq!(machine.asks("test", memory(1)), Outcome::Granted);
    assert_eq!(machine.text("asked").lines().count(), 2, "render has it");
}

/// Each time starts a Windows program, and many may wait at once.
#[test]
fn windows_is_asked_again_only_once_nothing_else_keeps_a_request_waiting() {
    let one_core = Needs {
        all_cores: true,
        ..memory(1)
    };
    let shapes = [
        ("cores", one_core),
        ("pool", memory(16)),
        ("card", on_card()),
    ];
    for (label, needs) in shapes {
        let mut machine = Machine::new(&format!("asked-{label}"));
        machine.host.limits.all_core_jobs = 1;
        let (total, free) = ((32 * GIB) >> 10, (12 * GIB) >> 10);
        let script = format!("echo asked >> asked; printf '{total} {free}\\r\\n'");
        machine.script("windows", &script);
        assert_eq!(machine.asks("first", needs.clone()), Outcome::Granted);
        assert_eq!(machine.text("asked").lines().count(), 1);

        let looks = std::cell::Cell::new(0);
        let mut reader = machine.reader();
        let read = Looks(|ledger: &Ledger, asks| {
            looks.set(looks.get() + 1);
            if looks.get() == 20 {
                let asked = machine.text("asked").lines().count();
                assert_eq!(asked, 2, "{label}: only as it came");
                machine.host.give_up("first").unwrap();
            }
            reader.read(ledger, asks)
        });
        let told = machine.host.wait(ask("next", needs), read, None).unwrap();
        assert_eq!(told, Outcome::Granted, "{label}");
        let asked = machine.text("asked").lines().count();
        assert_eq!(asked, 3, "{label}: and before it got room");
    }
}

#[test]
fn a_recent_answer_from_windows_does_unless_it_is_to_be_asked_anew() {
    let mut machine = Machine::new("recent");
    machine.programs.windows_recent_for = HOUR;
    machine.script("windows", "echo asked >> asked; echo 100 50");
    let mut reader = machine.reader();
    let mut asked_after = |windows| {
        let read = reader.read(&machine.ledger(), Asks { windows, ..ALL });
        assert_eq!(read.windows.is_none(), windows == AskWindows::No);
        machine.text("asked").lines().count()
    };
    assert_eq!(asked_after(AskWindows::UnlessRecent), 1);
    assert_eq!(asked_after(AskWindows::UnlessRecent), 1);
    assert_eq!(asked_after(AskWindows::No), 1);
    assert_eq!(asked_after(AskWindows::Anew), 2);
}

#[test]
fn a_recent_answer_from_windows_gives_nobody_room() {
    let needs = Needs {
        all_cores: true,
        ..in_windows(1)
    };
    let mut machine = Machine::new("recent-room");
    machine.host.limits.all_core_jobs = 1;
    machine.programs.windows_recent_for = HOUR;
    assert_eq!(machine.asks("first", needs.clone()), Outcome::Granted);

    let (stop, mut stops) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut looks = 0;
    let mut reader = machine.reader();
    let read = Looks(|ledger: &Ledger, asks| {
        looks += 1;
        if looks == 10 {
            let (total, free) = ((32 * GIB) >> 10, GIB >> 10);
            machine.script("windows", &format!("printf '{total} {free}\\r\\n'"));
            machine.host.give_up("first").unwrap();
        }
        if looks == 20 {
            std::io::Write::write_all(&mut stops, b"x").unwrap();
        }
        reader.read(ledger, asks)
    });
    let told = machine
        .host
        .wait(ask("next", needs), read, Some(stop.as_fd()));
    assert_eq!(told.unwrap(), Outcome::Stopped);
}

struct Looks<F>(F);

impl<F: FnMut(&Ledger, Asks) -> Readings> Reads for Looks<F> {
    fn read(&mut self, ledger: &Ledger, asks: Asks) -> Readings {
        (self.0)(ledger, asks)
    }
}

/// It hangs twice, then other programs still have its memory, then it is free.
#[test]
fn a_card_that_is_late_or_full_at_first_is_waited_for() {
    let mut machine = Machine::new("late-card");
    machine.programs.card.as_mut().unwrap().within = Duration::from_millis(200);
    machine.script(
        "card",
        "echo >> looks
         case $(wc -l < looks) in
             1 | 2) exec sleep 3600 ;;
             3 | 4) echo '16384, 1024' ;;
             *) echo '16384, 14336' ;;
         esac",
    );
    let needs = Needs {
        card: Some(CardNeed::Memory(8 * GIB)),
        ..memory(1)
    };
    assert_eq!(machine.asks("render", needs), Outcome::Granted);
    assert_eq!(machine.waited_for("render")[0], WaitReason::GpuSilent);
}

#[test]
fn a_failing_card_that_the_user_keeps_refuses_nobody() {
    let machine = Machine::new("kept");
    machine.script("card", "echo asked >> asked; exit 9");
    machine.host.reserve_card(Some(CardNeed::Whole)).unwrap();
    std::thread::scope(|threads| {
        let render = threads.spawn(|| machine.asks("render", on_card()));
        // Whatever happens, it is let go.
        let has_waited = (0..10_000).any(|_| {
            std::thread::sleep(Duration::from_millis(3));
            render.is_finished() || machine.text("asked").lines().count() > 9
        });
        let still_waits = !render.is_finished();
        machine.script("card", "echo '16384, 14336'");
        machine.host.reserve_card(None).unwrap();
        assert_eq!(render.join().unwrap(), Outcome::Granted);
        assert!(has_waited && still_waits);
    });
    // A look begun before it was let go can end after, without an answer.
    assert_eq!(machine.waited_for("render")[0], WaitReason::GpuReservation);
}

#[test]
fn a_card_that_fails_again_and_again_refuses_who_needs_it_with_its_words() {
    let mut machine = Machine::new("card");
    machine.script("card", "echo asked >> asked; echo 'NVML: lost' >&2; exit 9");
    let Outcome::CardFails(why) = machine.asks("render", on_card()) else {
        panic!("it was not refused");
    };
    assert!(why.contains("NVML: lost") && why.contains("card"), "{why}");
    assert_eq!(machine.text("asked").lines().count(), 5);
    let refused = ClaimEvent::Refused {
        why: Refusal::Failed,
        limit: Some(WaitReason::GpuSilent),
        numbers: None,
    };
    assert_eq!(machine.events("render").last(), Some(&refused));
    assert!(machine.ledger().waiting.is_empty());
    assert_eq!(machine.asks("build", memory(8)), Outcome::Granted);

    // Not before its time, and not for errors with an answer between. No
    // answer in time is none, and does not begin the count anew.
    // The others are to answer in it on a busy machine too.
    machine.programs.card.as_mut().unwrap().within = Duration::from_secs(5);
    let mut reader = machine.reader();
    let mut fails = || reader.read(&machine.ledger(), ALL).card_fails.is_some();
    assert!(!(0..4).any(|_| fails()));
    machine.script("card", "echo '16384, 14336'");
    assert!(!fails());
    for script in ["echo '16384, 20000'", "echo '1, 1'", "echo N/A", "true"] {
        machine.script("card", script);
        assert!(!fails(), "{script}");
    }
    machine.script("card", "exec sleep 3600");
    assert!(!fails());
    machine.script("card", "echo '16384, 1'; echo '16384, 1'");
    assert!(fails(), "two cards are not one");
    machine.programs.fails_after = HOUR;
    let mut reader = machine.reader();
    assert!((0..9).all(|_| reader.read(&machine.ledger(), ALL).card_fails.is_none()));
}
