//! Host's job starter with real processes. The starter, the gate and the
//! stand-in for `systemd-run` are this test binary run again as
//! [`child`]; the jobs are shell scripts.
//!
//! The cgroup tree is made of plain folders. A process is in a group while
//! it has the group's pipe open, which what it starts inherits; a shell on
//! the pipe's other end takes the folder away once nobody has it.
#![cfg(target_os = "linux")]

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::{PipeReader, Write as _};
use std::ops::ControlFlow;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;

use ahjo_admission::{CardNeed, Class, Needs, Settings};
use ahjo_host::admission::{
    Admission, Ages, Ask, AskWindows, Asker, CLAIM_VARIABLE, Card, Exit, Job, JobEnd, Ledger,
    Programs, Reader, Readings, Reads, Sccache, Scope, Scopes, Signals, Starter, Taken, clock_ms,
};
use ahjo_host::history;
use ahjo_host::meter::hours::{self, PrivateList};
use ahjo_host_contract::claims::{self, Asked, ClaimEvent, ClaimLine, EndedBy, GpuNeed, Refusal};
use ahjo_host_contract::history::{HeavyList, JobOutcome};
use ahjo_host_contract::record::{Measured, UserRef};
use ahjo_testkit::warden::Warden;
use inotify::{Inotify, WatchMask};
use serde::{Deserialize, Serialize};
use serde_json::json;

mod processes;
use processes::{TRACED, follow, may_be_followed, until, write_whole};

const GIB: u64 = 1 << 30;
const SLICE: &str = "jobs.slice";
const DIR: &str = "AHJO_STARTER_DIR";
const EXE: &str = "AHJO_STARTER_EXE";
const ASK: &str = "AHJO_STARTER_ASK";
/// The group a process is in, and its end of that group's pipe.
const GROUP: &str = "AHJO_STARTER_GROUP";
const GROUP_PIPE: &str = "AHJO_STARTER_GROUP_PIPE";
/// Set for a [`starter`] that leaves the group it is started in.
const LEAVES: &str = "AHJO_STARTER_LEAVES";

/// What a job's script begins with. It never outlives its test's folder.
const PRELUDE: &str = r#"
D=$AHJO_STARTER_DIR
begin() { cp "$D/state/ledger.json" "$D/ledger-at-start"; echo $$ > "$D/began"; }
wait_for() { while [ ! -e "$D/$1" ] && [ ! -e "$D/over" ] && [ -d "$D/state" ]; do sleep 0.01; done; }
run() { "$AHJO_STARTER_EXE" child starter "$@"; }
"#;

/// What a [`starter`] asks.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Asks {
    claim: String,
    /// In GiB, reserved and the ceiling.
    memory: u64,
    /// In GiB, as is what it said of the card.
    declared: Option<u64>,
    card: Option<CardNeed>,
    appears_ms: u64,
    sccache: Option<(PathBuf, u16)>,
    project: Option<String>,
    /// What it holds and what it may touch, in bytes, where it said so. Then
    /// Host works out its needs, and `memory` is not used.
    declares: Option<(Option<u64>, Option<u64>)>,
}

fn asks(claim: &str, memory: u64) -> Asks {
    Asks {
        claim: claim.into(),
        memory,
        declared: None,
        card: None,
        appears_ms: ahjo_testkit::timeout(Duration::from_secs(60)).as_millis() as u64,
        sccache: None,
        project: None,
        declares: None,
    }
}

fn admission(dir: &Path) -> Admission {
    let hour = 3_600_000;
    Admission {
        folder: dir.join("state"),
        record: dir.join("claims.jsonl"),
        cgroups: dir.join("cgroup"),
        job_slice: SLICE.into(),
        proc: "/proc".into(),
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
        // Nothing but the ledger wakes whoever waits, except that a job whose
        // starter was killed ends without a word there.
        look_every: Duration::from_millis(50),
        repeat_every: Duration::from_millis(hour),
        tell: |why| eprintln!("{why}"),
    }
}

/// What the groups hold is read from them; the rest is made up.
fn readings(reader: &mut Reader, ledger: &Ledger) -> Readings {
    fn taken<T>(value: T) -> Option<Taken<T>> {
        let at = clock_ms();
        Some(Taken { at, value })
    }
    Readings {
        card: taken(Card {
            total: 16 * GIB,
            free: 14 * GIB,
        }),
        card_fails: None,
        wsl_available: taken(26 * GIB),
        ..reader.read(
            ledger,
            ahjo_host::admission::Asks {
                windows: AskWindows::Anew,
                card: false,
            },
        )
    }
}

const NO_PROGRAMS: Programs = Programs {
    windows: None,
    card: None,
    fails_after: Duration::ZERO,
    windows_recent_for: Duration::ZERO,
    hand_back: Vec::new(),
};

fn ask(host: &Admission, asks: &Asks) -> Ask {
    let asker = asker(asks);
    let needs = match asks.declares {
        Some(_) => host.needs(&asker).0,
        None => Needs {
            hold: asks.memory * GIB,
            ceiling: asks.memory * GIB,
            windows: 0,
            card: asks.card,
            all_cores: false,
        },
    };
    Ask {
        claim: asks.claim.clone(),
        class: Class::Agent,
        needs,
        from: None,
        unit: None,
        asker,
    }
}

fn asker(asks: &Asks) -> Asker {
    let (hold, ceiling) = asks.declares.unwrap_or((None, None));
    Asker {
        program: Measured::Value("job.sh".into()),
        user: UserRef {
            uid: 1000,
            name: None,
        },
        project_folder: match &asks.project {
            Some(folder) => Measured::Value(folder.clone()),
            None => Measured::not("a test"),
        },
        session: Measured::not("a test"),
        within: std::env::var(CLAIM_VARIABLE).ok(),
        kind: None,
        declared: claims::Needs {
            wsl_memory: hold.or(asks.declared.map(|gib| gib * GIB)),
            wsl_ceiling: ceiling,
            windows_memory: None,
            gpu: asks.card.map(|card| match card {
                CardNeed::Whole => GpuNeed::Whole,
                CardNeed::Memory(memory) => GpuNeed::Memory(memory),
            }),
            all_cores: false,
        },
    }
}

/// This binary, to run one of its parts below with what is added after.
fn part(name: &str) -> Vec<OsString> {
    let exe = std::env::current_exe().unwrap().into_os_string();
    vec![exe, "child".into(), name.into()]
}

/// What the processes of these tests run. The loader calls it before `main`:
/// the test harness runs every test in a second thread, and a starter is to
/// have one alone.
#[used]
#[unsafe(link_section = ".init_array")]
static CHILD: extern "C" fn() = child;

extern "C" fn child() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|arg| arg != "child") || std::env::var_os(DIR).is_none() {
        return;
    }
    // As Rust does before `main`.
    // SAFETY: only this process's own settings change.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    match args.next().unwrap().to_str() {
        Some("starter") => starter(args),
        Some("gate") => gate(args.collect()),
        Some("scope") => scope(args),
        part => panic!("{part:?}"),
    }
    std::process::exit(0)
}

fn gate(args: Vec<OsString>) {
    let pipe = Path::new("/proc/self/fd").join(&args[0]);
    let pipe = std::fs::read_link(pipe).unwrap();
    let dir = PathBuf::from(std::env::var_os(DIR).unwrap());
    write_whole(&dir.join("gate"), pipe.to_str().unwrap());
    std::process::exit(ahjo_host::admission::gate(args.into_iter()))
}

fn command(args: Vec<OsString>) -> Command {
    let mut command = Command::new(&args[0]);
    command.args(&args[1..]);
    command
}

struct FakeScopes;

impl Scopes for FakeScopes {
    fn for_job(&self, scope: Scope) -> Command {
        let mut command = command(part("scope"));
        command.args([scope.unit, scope.program]);
        command.arg(scope.ceiling.to_string());
        assert_eq!(scope.slice, SLICE);
        command
    }

    fn for_daemon(&self, unit: &str) -> Command {
        let mut command = Command::new("env");
        command.arg(format!("UNIT={unit}"));
        command
    }

    fn fail(&self, _: BorrowedFd) -> Option<String> {
        None
    }
}

/// What the descriptors of this process that a program it becomes keeps lead
/// to, a line each.
fn passed_on() -> String {
    let mut all = String::new();
    for open in std::fs::read_dir("/proc/self/fd").unwrap() {
        let open = open.unwrap();
        let number = open.file_name().to_str().unwrap().parse().unwrap();
        // SAFETY: it only asks, of a descriptor that is open or is not.
        let flags = unsafe { libc::fcntl(number, libc::F_GETFD) };
        if flags >= 0 && flags & libc::FD_CLOEXEC == 0 {
            let to = std::fs::read_link(open.path()).unwrap();
            all.push_str(&format!("{}\n", to.display()));
        }
    }
    all
}

/// The process that starts a job.
fn starter(job: impl Iterator<Item = OsString>) {
    // SAFETY: this process has no other thread.
    unsafe {
        if std::env::var_os(LEAVES).is_some() {
            std::env::remove_var(LEAVES);
            leave_group();
        }
        may_be_followed();
        std::env::remove_var(TRACED);
    }
    let given = passed_on();
    let signals = Signals::take().unwrap();
    let dir = PathBuf::from(std::env::var_os(DIR).unwrap());
    let asks: Asks = serde_json::from_str(&std::env::var(ASK).unwrap()).unwrap();
    let starter = Starter {
        admission: admission(&dir),
        scopes: FakeScopes,
        gate: part("gate"),
        appears_within: Duration::from_millis(asks.appears_ms),
        sample_every: Duration::from_millis(10),
        sccache: asks.sccache.clone().map(|(program, port)| Sccache {
            program: program.into(),
            port,
        }),
    };
    let job = Job {
        ask: ask(&starter.admission, &asks),
        command: job.collect(),
        own_group: std::env::var_os(GROUP).map(PathBuf::from),
    };
    write_whole(&dir.join(format!("given-{}", asks.claim)), &given);
    let mut reader = Reader::new(&starter.admission, NO_PROGRAMS, None);
    let read = |ledger: &Ledger| readings(&mut reader, ledger);
    let JobEnd { exit, peak } = starter.run(job, read, &signals);
    let peak = format!("{:?} {:?}", peak.held, peak.touched);
    std::fs::write(dir.join(format!("peak-{}", asks.claim)), peak).unwrap();
    exit.leave()
}

/// Takes the folder `$1` away, by way of `$2`, once nobody has the pipe.
const KEEPER: &str = r#"cat; printf 'populated 0\n' > "$1/events.new"
mv "$1/events.new" "$1/cgroup.events"; mv "$1" "$2" && rm -r "$2""#;

/// In the place of `systemd-run`, puts its process in a new group
/// and becomes the program it is given.
fn scope(mut args: impl Iterator<Item = OsString>) {
    let mut next = || args.next().unwrap().into_string().unwrap();
    let (unit, program, ceiling) = (next(), next(), next());
    let dir = PathBuf::from(std::env::var_os(DIR).unwrap());
    write_whole(
        &dir.join("described"),
        &format!("{unit} {program} {ceiling}"),
    );
    match std::fs::read_to_string(dir.join("mode")).as_deref() {
        Ok("fails") => std::process::exit(1),
        Ok("late") => {
            while !dir.join("appear").exists() {
                if dir.join("over").exists() || !dir.exists() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(3));
            }
        }
        _ => {}
    }
    // SAFETY: no other thread of this process uses its environment.
    unsafe { leave_group() };
    let path = Path::new(SLICE).join(&unit);
    let group = dir.join("cgroup").join(&path);
    let (beside, aside) = (
        dir.join(format!("new-{unit}")),
        dir.join(format!("old-{unit}")),
    );
    let (keepers, ours) = std::io::pipe().unwrap();
    // Neither a child of the job nor in the terminal's foreground.
    let kept = Command::new("sh")
        .args(["-c", r#"exec 3<&0; sh -c "$0" keeper "$@" <&3 3<&- &"#])
        .arg(KEEPER)
        .args([&group, &aside])
        .stdin(keepers)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .status();
    assert!(kept.unwrap().success());
    std::fs::create_dir(&beside).unwrap();
    for (file, text) in [
        ("cgroup.events", "populated 1\n".to_owned()),
        ("cgroup.procs", format!("{}\n", std::process::id())),
        ("memory.stat", stat(0)),
        ("memory.peak", "4096\n".to_owned()),
    ] {
        std::fs::write(beside.join(file), text).unwrap();
    }
    std::fs::rename(beside, group).unwrap();
    std::fs::write(dir.join("appeared"), "").unwrap();
    // Above any number a shell or the harness uses, and open in the job.
    // SAFETY: the descriptor is open.
    let pipe = unsafe { libc::fcntl(ours.as_raw_fd(), libc::F_DUPFD, 100) };
    assert!(pipe >= 0, "{}", std::io::Error::last_os_error());
    write_whole(&dir.join("with-pipe"), &passed_on());
    let mut command = command(args.collect());
    command.env(GROUP, path).env(GROUP_PIPE, pipe.to_string());
    panic!("{}", command.exec());
}

/// # Safety
/// No other thread may use the environment.
unsafe fn leave_group() {
    if let Ok(pipe) = std::env::var(GROUP_PIPE) {
        // SAFETY: it is this process's own, and used for nothing else.
        unsafe {
            drop(OwnedFd::from_raw_fd(pipe.parse().unwrap()));
            std::env::remove_var(GROUP_PIPE);
            std::env::set_var(GROUP, "elsewhere.slice");
        }
    }
}

fn stat(anon: u64) -> String {
    format!("anon {anon}\nshmem 1\nkernel 2\n")
}

struct Machine {
    dir: PathBuf,
    host: Admission,
    /// Ends the scripts, however the test ends.
    _over: Warden,
}

/// A started starter.
struct Run {
    child: Child,
    /// Its other end is open in all that comes of the starter, the keepers
    /// of the groups too.
    left: PipeReader,
}

impl Machine {
    fn new(label: &str) -> Machine {
        let dir = ahjo_testkit::fresh_dir(&format!("starter-{label}"));
        std::fs::create_dir_all(dir.join("cgroup").join(SLICE)).unwrap();
        std::fs::write(dir.join("cgroup/cgroup.procs"), "").unwrap();
        let slice = dir.join("cgroup").join(SLICE);
        std::fs::write(slice.join("cgroup.events"), "populated 0\n").unwrap();
        let host = admission(&dir);
        host.create().unwrap();
        Machine {
            host,
            _over: Warden::new(r#"touch "$1/over""#, &[dir.as_os_str()]),
            dir,
        }
    }

    fn command(&self, asks: &Asks, job: &[&str]) -> Command {
        let mut command = command(part("starter"));
        command
            .args(job)
            .env(DIR, &self.dir)
            .env(EXE, std::env::current_exe().unwrap())
            .env(ASK, serde_json::to_string(asks).unwrap())
            .env_remove(CLAIM_VARIABLE)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(self.said());
        command
    }

    /// What the starters and jobs say, kept for the test.
    fn said(&self) -> File {
        let mut options = File::options();
        let file = options.create(true).append(true);
        file.open(self.dir.join("said")).unwrap()
    }

    fn start(&self, asks: &Asks, script: &str) -> Run {
        let script = format!("{PRELUDE}{script}");
        self.run(self.command(asks, &["sh", "-c", &script]))
    }

    fn run(&self, mut command: Command) -> Run {
        let (left, theirs) = std::io::pipe().unwrap();
        let fd = theirs.as_raw_fd();
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                // Above any number a shell uses: the keepers' own takes 3, and
                // one that lost this pipe to it would not be waited for.
                if libc::fcntl(fd, libc::F_DUPFD, 100) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        Run {
            child: command.spawn().unwrap(),
            left,
        }
    }

    fn has(&self, file: &str) -> bool {
        self.dir.join(file).exists()
    }

    fn until_has(&self, file: &str) {
        until(file, || self.has(file));
    }

    fn put(&self, file: &str, text: &str) {
        write_whole(&self.dir.join(file), text);
    }

    fn text(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join(file)).unwrap_or_default()
    }

    fn ledger(&self) -> Ledger {
        self.host.show().unwrap().ledger
    }

    fn granted(&self) -> Vec<String> {
        let granted = self.ledger().granted.into_iter();
        granted.map(|grant| grant.claim).collect()
    }

    fn group(&self, claim: &str) -> PathBuf {
        let unit = format!("host-{claim}.scope");
        self.dir.join("cgroup").join(SLICE).join(unit)
    }

    /// Writes what the meter would of the job's group, with a sample where
    /// something was `touched`.
    fn meters(&self, claim: &str, at: u64, touched: Option<u64>) {
        let group = format!("g-{claim}");
        let add = |file: &str, line: serde_json::Value| {
            let path = self.dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut options = File::options();
            let mut file = options.create(true).append(true).open(path).unwrap();
            writeln!(file, "{line}").unwrap();
        };
        let unit = format!("host-{claim}.scope");
        add(
            "groups.jsonl",
            json!({"event": "appeared", "v": 1, "group": group, "at": at, "unit": unit,
                   "path": format!("{SLICE}/{unit}"), "uid": 1000, "cadence": "job",
                   "found": "event"}),
        );
        add(
            "groups.jsonl",
            json!({"event": "ended", "v": 1, "group": group, "at": at + 1000,
                   "noticed_at": at + 1000, "last_sample_at": at, "ending": {"not_measured": "a test"}}),
        );
        add(
            "attribution.jsonl",
            json!({"v": 1, "group": group, "at": at, "pid": 7, "program": "job.sh",
                   "user": {"uid": 1000, "name": null}, "project_folder": PROJECT,
                   "session": {"name": "s", "tmux_id": "$1", "harness": null, "key": null},
                   "heavy": null, "gpu": null}),
        );
        let day = File::options()
            .create(true)
            .append(true)
            .open(self.series(at));
        let Some(touched) = touched else {
            day.unwrap();
            return;
        };
        let line = json!({"v": 1, "group": group, "t": at, "current": GIB,
            "memory_peak": touched, "anon": GIB, "shmem": 0, "kernel": 0, "file": 0,
            "file_mapped": 0, "swap": 0, "swap_peak": 0, "ceiling": null, "ceiling_hits": 0,
            "oom_kills": 0, "refaults_file": 0, "major_faults": 0, "mem_pressure_some_us": 0,
            "mem_pressure_full_us": 0, "io_pressure_some_us": 0, "cpu_usec": 1, "pids": 1});
        writeln!(day.unwrap(), "{line}").unwrap();
    }

    fn series(&self, at: u64) -> PathBuf {
        let folder = self.dir.join("series");
        std::fs::create_dir_all(&folder).unwrap();
        folder.join(format!("{}.jsonl", hours::day(at)))
    }

    /// Any transaction: whoever comes next clears away what is over.
    fn passes(&self) {
        self.host.reserve_card(None).unwrap();
    }

    fn events(&self, claim: &str) -> Vec<ClaimEvent> {
        let text = self.text("claims.jsonl");
        let lines = text
            .lines()
            .map(|line| serde_json::from_str::<ClaimLine>(line).unwrap());
        lines
            .filter(|line| line.claim == claim)
            .map(|line| line.event)
            .collect()
    }

    #[track_caller]
    fn asked(&self, claim: &str) -> Asked {
        match self.events(claim).into_iter().next() {
            Some(ClaimEvent::Asked(asked)) => *asked,
            other => panic!("{other:?}"),
        }
    }

    fn released(&self, claim: &str) -> Vec<(Option<i32>, Option<EndedBy>)> {
        let events = self.events(claim).into_iter();
        events
            .filter_map(|event| match event {
                ClaimEvent::Released { exit, ended_by, .. } => Some((exit, ended_by)),
                _ => None,
            })
            .collect()
    }

    /// Nothing runs, nothing has room, and no job ever began.
    #[track_caller]
    fn has_started_nothing(&self, run: Run) {
        run.until_nothing_is_left();
        assert!(!self.has("began"));
        assert!(!self.group("job").exists());
        assert_eq!(self.ledger().granted, []);
        assert_eq!(self.ledger().ended, []);
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        } else {
            eprintln!("said: {}", self.text("said"));
        }
    }
}

impl Run {
    fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    #[track_caller]
    fn ends(&mut self) -> ExitStatus {
        let mut status = None;
        until("the starter to end", || {
            status = self.child.try_wait().unwrap();
            status.is_some()
        });
        status.unwrap()
    }

    #[track_caller]
    fn ends_with(&mut self, code: i32) {
        assert_eq!(self.ends().code(), Some(code));
    }

    fn is_nothing_left(&self) -> bool {
        let mut left = libc::pollfd {
            fd: self.left.as_raw_fd(),
            events: 0,
            revents: 0,
        };
        // SAFETY: one descriptor, open here.
        unsafe { libc::poll(&mut left, 1, 0) == 1 }
    }

    #[track_caller]
    fn until_nothing_is_left(&self) {
        until("every process to end", || self.is_nothing_left());
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn now_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.unwrap().as_millis() as u64
}

fn send(pid: i32, signal: i32) {
    // SAFETY: the pid is of a process the test knows to run.
    assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
}

fn state(pid: i32) -> char {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    stat.rsplit(") ").next().unwrap().chars().next().unwrap()
}

/// Whether `signal` was sent to the process and is not yet taken.
fn is_pending(pid: i32, signal: i32) -> bool {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let pending = status.lines().find_map(|line| line.strip_prefix("ShdPnd:"));
    let pending = u64::from_str_radix(pending.unwrap().trim(), 16).unwrap();
    pending & (1 << (signal - 1)) != 0
}

const ENDED: Option<EndedBy> = Some(EndedBy::Itself);
const NOT_STARTED: [(Option<i32>, Option<EndedBy>); 1] = [(None, Some(EndedBy::NotStarted))];

#[test]
fn a_job_begins_with_its_grant_in_its_scope_and_the_starter_ends_as_it_does() {
    let machine = Machine::new("runs");
    let script = format!(
        "{PRELUDE} begin; echo \"$HOST_CLAIM $1\" > \"$D/given\"; cat \"$D/described\" > \"$D/was\"; exit 7"
    );
    let job = ["sh", "-c", &script, "sh", "a-secret"];
    let mut run = machine.run(machine.command(&asks("job", 4), &job));
    run.ends_with(7);
    assert_eq!(machine.text("given"), "job a-secret\n");
    let at_start: Ledger = serde_json::from_str(&machine.text("ledger-at-start")).unwrap();
    let grant = &at_start.granted[0];
    assert_eq!(grant.unit.as_deref(), Some("host-job.scope"));
    let group = grant.group.as_ref().expect("confirmed before it began");
    assert_eq!(group.path, Path::new("jobs.slice/host-job.scope"));
    // As the starter returned: nobody had to clear away after it.
    let ledger = machine.ledger();
    assert!(ledger.granted.is_empty() && ledger.ended.is_empty());
    assert_eq!(machine.released("job"), [(Some(7), ENDED)]);
    assert_eq!(
        machine.text("was"),
        format!("host-job.scope sh {}", 4 * GIB)
    );
    for file in ["ledger-at-start", "claims.jsonl", "was"] {
        assert!(!machine.text(file).contains("a-secret"), "{file}");
    }
}

/// Scenario 11, the exit codes.
#[test]
fn the_exit_codes_are_the_ones_callers_know() {
    let machine = Machine::new("codes");
    let file = machine.dir.join("not-a-program");
    std::fs::write(&file, "").unwrap();
    let ends = |claim: &str, memory, program: &str| {
        let job = [program];
        machine
            .run(machine.command(&asks(claim, memory), &job))
            .ends()
    };
    assert_eq!(ends("missing", 1, "/no/such/program").code(), Some(127));
    assert_eq!(machine.released("missing"), [(Some(127), ENDED)]);
    assert_eq!(ends("no", 1, file.to_str().unwrap()).code(), Some(126));
    assert_eq!(ends("huge", 17, "true").code(), Some(75));
    let mut killed = machine.start(&asks("killed", 1), "kill -KILL $$");
    assert_eq!(killed.ends().signal(), Some(libc::SIGKILL));
    assert_eq!(machine.released("killed"), [(Some(137), ENDED)]);

    machine.put("mode", "fails");
    assert_eq!(ends("fails", 1, "true").code(), Some(125));
    assert_eq!(machine.released("fails"), NOT_STARTED);
    assert_eq!(machine.ledger().granted, []);

    std::fs::remove_file(machine.dir.join("state/ledger.json")).unwrap();
    assert_eq!(ends("none", 1, "true").code(), Some(69));
    machine.put("state/ledger.json", "{");
    assert_eq!(ends("broken", 1, "true").code(), Some(69));
}

#[test]
fn a_scope_that_never_appears_is_given_up_with_its_room() {
    let machine = Machine::new("never");
    machine.put("mode", "late");
    let asks = Asks {
        appears_ms: 200,
        ..asks("job", 4)
    };
    let mut run = machine.start(&asks, "begin");
    run.ends_with(125);
    // At once, by the starter itself.
    assert_eq!(machine.ledger().granted, []);
    assert_eq!(machine.released("job"), NOT_STARTED);
    assert!(machine.text("said").contains("did not appear within"));
    machine.has_started_nothing(run);
}

#[test]
fn a_scope_that_appears_after_its_starter_died_starts_nothing() {
    let machine = Machine::new("late");
    machine.put("mode", "late");
    let mut run = machine.start(&asks("job", 16), "begin");
    machine.until_has("described");
    run.child.kill().unwrap();
    run.ends();
    machine.passes();
    assert_eq!(machine.granted(), [""; 0]);
    machine.put("appear", "");
    machine.until_has("appeared");
    machine.has_started_nothing(run);
    let unknown = [(None, Some(EndedBy::Unknown))];
    assert_eq!(machine.released("job"), unknown);
}

/// Scenario 11, the signals before there is a job.
#[test]
fn a_signal_before_the_gate_opens_prevents_the_start() {
    // While it waits.
    let machine = Machine::new("waits");
    let mut other = machine.start(&asks("other", 16), "wait_for end");
    until("the other to run", || machine.group("other").exists());
    let mut run = machine.start(&asks("job", 4), "begin");
    let is_waiting = || machine.ledger().waiting.iter().any(|w| w.claim == "job");
    until("it to wait", is_waiting);
    send(run.pid(), libc::SIGTERM);
    assert_eq!(run.ends().signal(), Some(libc::SIGTERM));
    assert!(matches!(
        machine.events("job").last(),
        Some(ClaimEvent::Refused {
            why: Refusal::AskerGaveUp,
            ..
        })
    ));
    machine.put("end", "");
    other.ends_with(0);
    machine.has_started_nothing(run);

    // It has room, and no scope yet.
    let machine = Machine::new("granted");
    machine.put("mode", "late");
    let mut run = machine.start(&asks("job", 4), "begin");
    machine.until_has("described");
    send(run.pid(), libc::SIGHUP);
    assert_eq!(run.ends().signal(), Some(libc::SIGHUP));
    assert_eq!(machine.released("job"), NOT_STARTED);
    machine.put("appear", "");
    machine.has_started_nothing(run);

    // Its scope is there, and it waits for the lock to say so.
    let machine = Machine::new("appeared");
    machine.put("mode", "late");
    let mut run = machine.start(&asks("job", 4), "begin");
    machine.until_has("described");
    let lock = File::open(machine.dir.join("state/ledger.lock")).unwrap();
    lock.lock().unwrap();
    machine.put("appear", "");
    until("it to wait for the lock", || {
        let locks = std::fs::read_to_string("/proc/locks").unwrap();
        let mut blocked = locks.lines().filter(|line| line.contains("-> FLOCK"));
        blocked.any(|line| line.contains(&format!(" {} ", run.pid())))
    });
    send(run.pid(), libc::SIGINT);
    lock.unlock().unwrap();
    assert_eq!(run.ends().signal(), Some(libc::SIGINT));
    assert_eq!(machine.released("job"), NOT_STARTED);
    machine.has_started_nothing(run);
}

/// Scenario 11, the signals while the job runs.
#[test]
fn a_running_job_is_asked_what_its_starter_is_asked() {
    let machine = Machine::new("passes");
    let script = r#"
        trap 'echo HUP >> "$D/heard"' HUP
        trap 'echo INT >> "$D/heard"' INT
        trap 'echo QUIT >> "$D/heard"' QUIT
        trap 'echo USR1 >> "$D/heard"' USR1
        trap 'echo USR2 >> "$D/heard"' USR2
        trap 'echo TERM >> "$D/heard"; exit 42' TERM
        begin; wait_for never"#;
    let mut run = machine.start(&asks("job", 4), script);
    machine.until_has("began");
    let mut heard = String::new();
    for (signal, name) in [
        (libc::SIGHUP, "HUP\n"),
        (libc::SIGINT, "INT\n"),
        (libc::SIGQUIT, "QUIT\n"),
        (libc::SIGUSR1, "USR1\n"),
        (libc::SIGUSR2, "USR2\n"),
        (libc::SIGTERM, "TERM\n"),
    ] {
        send(run.pid(), signal);
        heard += name;
        until(name, || machine.text("heard") == heard);
    }
    run.ends_with(42);
}

/// A shell that waits for its program would end without it.
#[test]
fn all_of_a_job_with_the_card_is_asked_at_once() {
    let machine = Machine::new("passes-all");
    let script = r#"
        export D; sh -c '
            echo $$ >> "$D/cgroup/$AHJO_STARTER_GROUP/cgroup.procs"
            trap "echo > \"$D/told\"; exit" TERM
            echo > "$D/stays"
            while [ -d "$D/state" ] && [ ! -e "$D/over" ]; do sleep 0.01; done' &
        wait_for stays; begin; wait_for never"#;
    let asks = Asks {
        card: Some(CardNeed::Memory(GIB)),
        ..asks("job", 4)
    };
    let mut run = machine.start(&asks, script);
    machine.until_has("began");
    send(run.pid(), libc::SIGTERM);
    until("the program below the shell to be told", || {
        machine.has("told")
    });
    assert!(run.child.wait().unwrap().code() != Some(0));
}

#[test]
fn a_starter_begun_with_hangups_ignored_waits_on_after_one() {
    let machine = Machine::new("nohup");
    let mut other = machine.start(&asks("other", 16), "wait_for end");
    until("the other to run", || machine.group("other").exists());
    let script = format!("{PRELUDE} begin; kill -HUP $$; exit 3");
    let mut command = machine.command(&asks("job", 4), &["sh", "-c", &script]);
    // SAFETY: the one call is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut run = machine.run(command);
    let is_waiting = || machine.ledger().waiting.iter().any(|w| w.claim == "job");
    until("it to wait", is_waiting);
    send(run.pid(), libc::SIGHUP);
    machine.put("end", "");
    other.ends_with(0);
    run.ends_with(3);
}

/// A shell with a terminal, that runs `script` with what a test starts in its
/// foreground.
fn in_terminal(machine: &Machine, script: &str, job: &str) -> (Run, File) {
    // Closed on exec from the first: a process another test starts meanwhile
    // would keep the terminal from closing.
    let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    // SAFETY: each is new, and nothing else has it.
    let (ours, theirs) = unsafe {
        let ours = libc::posix_openpt(flags);
        assert!(ours >= 0, "{}", std::io::Error::last_os_error());
        let ours = File::from_raw_fd(ours);
        assert_eq!(libc::unlockpt(ours.as_raw_fd()), 0);
        let theirs = libc::ioctl(ours.as_raw_fd(), libc::TIOCGPTPEER, flags);
        assert!(theirs >= 0, "{}", std::io::Error::last_os_error());
        (ours, OwnedFd::from_raw_fd(theirs))
    };
    let mut command = Command::new("sh");
    command
        .args(["-mc", &format!("{PRELUDE}{script}"), "sh"])
        .arg(format!("{PRELUDE}{job}"))
        .env(DIR, &machine.dir)
        .env(EXE, std::env::current_exe().unwrap())
        .env(ASK, serde_json::to_string(&asks("job", 4)).unwrap())
        .env_remove(CLAIM_VARIABLE)
        .stdin(theirs)
        .stdout(Stdio::null())
        .stderr(machine.said());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            match libc::ioctl(0, libc::TIOCSCTTY, 0) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    (machine.run(command), ours)
}

/// The job is away from the terminal here, so what it hears is from the
/// starter alone. Another process in the foreground tells when the terminal
/// has sent its signal.
#[test]
fn ctrl_c_is_the_terminals_to_send_and_not_passed_on() {
    let machine = Machine::new("ctrl-c");
    let foreground = r#"run sh -c "$1" | sh -c '
        trap "echo > \"$1/seen\"" INT; echo > "$1/looks"
        while [ ! -e "$1/heard" ] && [ -d "$1/state" ] && [ ! -e "$1/over" ]; do sleep 0.01; done
    ' sh "$D""#;
    let job = r#"exec setsid sh -c 'trap "echo INT >> \"$D/heard\"" INT
        trap "echo TERM >> \"$D/heard\"" TERM
        echo > "$D/began"
        while [ -d "$D/state" ] && [ ! -e "$D/over" ] && [ ! -e "$D/end" ]; do sleep 0.01; done
        exit 9'"#;
    let job = format!("export D; {job}");
    let (run, mut terminal) = in_terminal(&machine, foreground, &job);
    machine.until_has("began");
    machine.until_has("looks");
    let starter = machine.ledger().granted[0].starter.pid as i32;
    terminal.write_all(b"\x03").unwrap();
    machine.until_has("seen");
    until("the starter to take it", || {
        !is_pending(starter, libc::SIGINT)
    });
    // One more thing the starter does after it took the signal.
    let mut reads = reads_of(&machine.group("job").join("memory.stat"));
    reads.read_events_blocking(&mut [0; 4096]).unwrap();
    // Had the job been sent the INT, it would say so before this.
    send(starter, libc::SIGTERM);
    let heard = |all: &str| until(all, || machine.text("heard").ends_with(all));
    heard("TERM\n");
    send(starter, libc::SIGINT);
    heard("INT\n");
    assert_eq!(machine.text("heard"), "TERM\nINT\n");
    machine.put("end", "");
    until("the job's end", || {
        machine.released("job") == [(Some(9), ENDED)]
    });
    drop(terminal);
    run.until_nothing_is_left();
}

/// Its starter is not told to stop before it has taken what came before.
fn hears_only_the_term(machine: &Machine, starter: i32) {
    until("the starter to take the hangup", || {
        !is_pending(starter, libc::SIGHUP)
    });
    // One more thing the starter does after it took the signal.
    let mut reads = reads_of(&machine.group("job").join("memory.stat"));
    reads.read_events_blocking(&mut [0; 4096]).unwrap();
    send(starter, libc::SIGTERM);
    until("TERM", || machine.text("heard").ends_with("TERM\n"));
    assert_eq!(machine.text("heard"), "TERM\n");
}

/// Away from the terminal, so what it hears is from the starter alone.
const AWAY: &str = r#"export D; exec setsid sh -c 'trap "echo HUP >> \"$D/heard\"" HUP
    trap "echo TERM >> \"$D/heard\"" TERM
    echo > "$D/began"
    while [ -d "$D/state" ] && [ ! -e "$D/over" ] && [ ! -e "$D/end" ]; do sleep 0.01; done
    exit 9'"#;

/// Once the shell that led the session is gone, its whole foreground is
/// sent the hangup.
#[test]
fn a_hangup_the_terminal_sent_the_job_too_is_not_passed_on() {
    let machine = Machine::new("hangup");
    let foreground = r#"run sh -c "$1" | sh -c '
        trap "echo > \"$1/seen\"" HUP; echo > "$1/looks"
        while [ ! -e "$1/heard" ] && [ -d "$1/state" ] && [ ! -e "$1/over" ]; do sleep 0.01; done
    ' sh "$D""#;
    let (mut run, terminal) = in_terminal(&machine, foreground, AWAY);
    machine.until_has("began");
    machine.until_has("looks");
    let starter = machine.ledger().granted[0].starter.pid as i32;
    run.child.kill().unwrap();
    machine.until_has("seen");
    hears_only_the_term(&machine, starter);
    machine.put("end", "");
    run.until_nothing_is_left();
    assert_eq!(machine.released("job"), [(Some(9), ENDED)]);
    drop(terminal);
}

/// A terminal that closes tells only the process that leads its session.
#[test]
fn a_hangup_the_starter_alone_was_sent_is_passed_on() {
    let machine = Machine::new("leads");
    let leads = r#"exec "$AHJO_STARTER_EXE" child starter sh -c "$1""#;
    let (mut run, terminal) = in_terminal(&machine, leads, AWAY);
    machine.until_has("began");
    drop(terminal);
    until("the hangup", || machine.text("heard") == "HUP\n");
    machine.put("end", "");
    run.ends_with(9);
}

fn reads_of(file: &Path) -> Inotify {
    let reads = Inotify::init().unwrap();
    reads.watches().add(file, WatchMask::CLOSE_NOWRITE).unwrap();
    reads
}

#[test]
fn ctrl_z_stops_the_job_and_not_its_starter() {
    let machine = Machine::new("ctrl-z");
    let foreground = r#"run sh -c "$1"; echo $? > "$D/status""#;
    // It starts nothing: a shell stopped while it does is not seen as stopped.
    let job = r#"mkfifo "$D/end"; begin; read -r _ < "$D/end"; exit 5"#;
    let (run, mut terminal) = in_terminal(&machine, foreground, job);
    machine.until_has("began");
    let starter = machine.ledger().granted[0].starter.pid as i32;
    until("the job's number", || machine.text("began").ends_with('\n'));
    let job: i32 = machine.text("began").trim().parse().unwrap();
    terminal.write_all(b"\x1a").unwrap();
    until("the job to stop", || state(job) == 'T');
    until("the starter to be sent it", || {
        is_pending(starter, libc::SIGTSTP)
    });
    // It goes on measuring.
    let mut reads = reads_of(&machine.group("job").join("memory.stat"));
    reads.read_events_blocking(&mut [0; 4096]).unwrap();
    reads.read_events_blocking(&mut [0; 4096]).unwrap();
    assert_eq!(machine.granted(), ["job"]);
    // SAFETY: the job and what it runs are one process group.
    unsafe { libc::killpg(libc::getpgid(job), libc::SIGCONT) };
    std::fs::write(machine.dir.join("end"), "\n").unwrap();
    until("the starter to end", || machine.text("status") == "5\n");
    drop(terminal);
    run.until_nothing_is_left();
}

/// The job's child is stopped with it, and has to go on to end.
#[test]
fn a_stopped_job_hears_what_ends_it() {
    let job = r#"
        begin; export D; sh -c '
            echo $$ >> "$D/cgroup/$AHJO_STARTER_GROUP/cgroup.procs"; echo $$ > "$D/inner"
            exec sleep 300'
        exit 5"#;
    for (label, signal) in [
        ("stopped-int", libc::SIGINT),
        ("stopped-term", libc::SIGTERM),
    ] {
        let machine = Machine::new(label);
        let (run, mut terminal) = in_terminal(&machine, r#"run sh -c "$1""#, job);
        until("the job's child", || machine.text("inner").ends_with('\n'));
        let starter = machine.ledger().granted[0].starter.pid as i32;
        terminal.write_all(b"\x1a").unwrap();
        let [first, inner] =
            ["began", "inner"].map(|file| machine.text(file).trim().parse().unwrap());
        until("both to stop", || {
            state(first) == 'T' && state(inner) == 'T'
        });
        if signal == libc::SIGINT {
            terminal.write_all(b"\x03").unwrap();
        } else {
            send(starter, signal);
            // The child is not sent this one, and goes on until the terminal
            // closes.
            let first = PathBuf::from(format!("/proc/{first}"));
            until("the first to end", || !first.exists());
            until("its child to go on", || state(inner) != 'T');
            drop(terminal);
        }
        until("the job's end", || {
            machine.released("job") == [(Some(128 + signal), ENDED)]
        });
        run.until_nothing_is_left();
    }
}

#[test]
fn ctrl_c_reaches_a_daemon_left_behind() {
    let machine = Machine::new("ctrl-c-daemon");
    // Not begun with `&`, for which a shell has it ignore INT.
    let job = r#"
        export D; setsid -f sh -c '
            echo $$ > "$D/cgroup/$AHJO_STARTER_GROUP/cgroup.procs"
            trap "echo > \"$D/told\"; exit" INT
            echo > "$D/stays"
            while [ -d "$D/state" ] && [ ! -e "$D/over" ]; do sleep 0.01; done'
        wait_for stays; exit 3"#;
    let foreground = r#"run sh -c "$1"; echo $? > "$D/status""#;
    let (run, mut terminal) = in_terminal(&machine, foreground, job);
    until("the starter to say so", || {
        machine.text("said").contains("left something running")
    });
    terminal.write_all(b"\x03").unwrap();
    until("the starter to end", || machine.text("status") == "3\n");
    assert!(machine.has("told"));
    drop(terminal);
    run.until_nothing_is_left();
}

#[test]
fn a_job_has_its_callers_input_output_and_folder_and_nothing_open_of_its_starters() {
    let machine = Machine::new("given");
    let folder = machine.dir.join("folder");
    std::fs::create_dir(&folder).unwrap();
    let script = r#"
        read -r line; echo "$line in $(pwd -P)"
        # The one the shell lists them by is among them, and gone by then.
        for open in /proc/$$/fd/*; do
            [ ! -L "$open" ] || readlink "$open"
        done > "$D/open""#;
    let script = format!("{PRELUDE}{script}");
    let mut command = machine.command(&asks("job", 4), &["sh", "-c", &script]);
    command
        .env(CLAIM_VARIABLE, "someone-elses")
        .current_dir(&folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut run = machine.run(command);
    let mut input = run.child.stdin.take().unwrap();
    input.write_all(b"words\n").unwrap();
    run.ends_with(0);
    let said = std::io::read_to_string(run.child.stdout.take().unwrap()).unwrap();
    let folder = folder.canonicalize().unwrap();
    assert_eq!(said, format!("words in {}\n", folder.display()));
    let (gate, open) = (machine.text("gate"), machine.text("open"));
    assert!(gate.starts_with("socket:") && open.contains("pipe:"));
    assert!(!open.lines().any(|open| open == gate), "{gate}: {open}");
    // Nor any other of the starter's: its signals, its end of the socket, the
    // ledger. What its caller left open for it is the job's too, as with any
    // program that becomes another, and so is the pipe that stands for the
    // group here, the one the stand-in for `systemd-run` has beside those.
    let (given, scope) = (machine.text("given-job"), machine.text("with-pipe"));
    let is_given = |open: &str| given.lines().any(|given| given == open);
    let list = machine.dir.join("open");
    let others: BTreeSet<&str> = (open.lines())
        .filter(|open| !is_given(open) && Path::new(open) != list)
        .collect();
    let pipes = others.iter().filter(|open| open.starts_with("pipe:"));
    assert_eq!(pipes.count(), 1, "{others:?} beside {given}");
    assert_eq!(others.len(), 1, "{others:?} beside {given}");
    assert!(others.iter().all(|open| scope.contains(open)), "{scope}");
    assert_eq!(
        machine.asked("job").within.as_deref(),
        Some("someone-elses")
    );
}

#[test]
fn signals_are_not_taken_beside_another_thread() {
    let (end, ends) = std::sync::mpsc::channel::<()>();
    let other = std::thread::spawn(move || ends.recv());
    let refused = Signals::take().err().expect("there is another thread");
    assert!(
        refused.to_string().contains("one thing at a time"),
        "{refused}"
    );
    drop(end);
    let _ = other.join();
}

/// Scenario 9, as it was settled: the claim and its starter stay until the
/// whole group is empty.
#[test]
fn a_daemon_left_behind_keeps_the_room_and_hears_the_signals() {
    let machine = Machine::new("daemon");
    let script = r#"
        export D; setsid sh -c '
            echo $$ > "$AHJO_STARTER_DIR/cgroup/$AHJO_STARTER_GROUP/cgroup.procs"
            trap "echo > \"$D/told\"; exit" TERM
            echo > "$D/stays"
            while [ -d "$D/state" ] && [ ! -e "$D/over" ]; do sleep 0.01; done' &
        wait_for stays; begin; exit 3"#;
    let mut run = machine.start(&asks("job", 16), script);
    machine.until_has("began");
    until("the starter to say so", || {
        machine.text("said").contains("left something running")
    });
    machine.passes();
    assert_eq!(machine.granted(), ["job"]);
    assert_eq!(machine.released("job"), []);
    assert_eq!(run.child.try_wait().unwrap(), None);
    send(run.pid(), libc::SIGTERM);
    run.ends_with(3);
    assert!(machine.has("told"));
    assert_eq!(machine.released("job"), [(Some(3), ENDED)]);
    assert_eq!(machine.ledger().granted, []);
}

#[test]
fn what_is_left_in_a_group_below_the_jobs_hears_the_signals() {
    let machine = Machine::new("below");
    let script = r#"
        export D; setsid sh -c '
            G="$AHJO_STARTER_DIR/cgroup/$AHJO_STARTER_GROUP"
            mkdir -p "$G/a/b"; echo $$ > "$G/a/b/cgroup.procs"; : > "$G/cgroup.procs"
            trap "echo > \"$D/told\"; exit" TERM
            echo > "$D/stays"
            while [ -d "$D/state" ] && [ ! -e "$D/over" ]; do sleep 0.01; done' &
        wait_for stays; begin; exit 3"#;
    let mut run = machine.start(&asks("job", 16), script);
    until("the starter to say so", || {
        machine.text("said").contains("left something running")
    });
    send(run.pid(), libc::SIGTERM);
    run.ends_with(3);
    assert!(machine.has("told"));
}

/// It names the claim of the job it came from, and has none of its room.
#[test]
fn a_daemon_that_took_the_claims_id_out_of_the_scope_asks_for_itself() {
    let machine = Machine::new("stray");
    let stray = serde_json::to_string(&asks("stray", 10)).unwrap();
    machine.put("stray.json", &stray);
    let script = r#"
        AHJO_STARTER_LEAVES=1 AHJO_STARTER_ASK=$(cat "$D/stray.json") \
            setsid "$AHJO_STARTER_EXE" child starter \
            sh -c 'echo "$HOST_CLAIM" > "$AHJO_STARTER_DIR/ran"' &
        wait_for end"#;
    let mut run = machine.start(&asks("job", 10), script);
    until("the daemon to wait, and the record to say so", || {
        let ledger = machine.ledger();
        ledger.waiting.iter().any(|w| w.claim == "stray") && ledger.unwritten.is_empty()
    });
    assert!(!machine.has("ran"));
    assert_eq!(machine.asked("stray").within.as_deref(), Some("job"));
    machine.put("end", "");
    run.ends_with(0);
    run.until_nothing_is_left();
    assert_eq!(machine.text("ran"), "stray\n");
    assert_eq!(machine.released("stray"), [(Some(0), ENDED)]);
}

/// Scenario 11, the nested call.
#[test]
fn a_job_inside_a_job_uses_its_room() {
    let machine = Machine::new("nested");
    let nested = |claim: &str, declared, card| {
        let asks = Asks {
            declared,
            card,
            ..asks(claim, 16)
        };
        let text = serde_json::to_string(&asks).unwrap();
        machine.put(&format!("{claim}.json"), &text);
    };
    nested("shares", None, None);
    nested("fits", Some(8), None);
    nested("more", Some(9), None);
    nested("card", None, Some(CardNeed::Memory(GIB)));
    let script = r#"
        for claim in shares fits more card; do
            export AHJO_STARTER_ASK="$(cat "$D/$claim.json")"
            run sh -c 'echo "$HOST_CLAIM $AHJO_STARTER_GROUP" >> "$AHJO_STARTER_DIR/ran"; exit 5'
            echo "$claim $?" >> "$D/codes"
        done
        unset HOST_CLAIM
        AHJO_STARTER_ASK="$(cat "$D/shares.json")" run sh -c 'exit 6'
        echo "unnamed $?" >> "$D/codes""#;
    machine.start(&asks("job", 8), script).ends_with(0);
    assert_eq!(
        machine.text("codes"),
        "shares 5\nfits 5\nmore 75\ncard 75\nunnamed 6\n"
    );
    let inside = "job jobs.slice/host-job.scope\n";
    assert_eq!(machine.text("ran"), format!("{inside}{inside}"));
    let said = machine.text("said");
    assert!(said.contains("more of the graphics card than") && said.contains("will not help"));
    for claim in ["shares", "fits", "more", "card"] {
        assert_eq!(machine.events(claim), [], "{claim} asked for nothing");
    }
}

#[test]
fn the_most_a_job_held_is_seen_though_it_let_go_of_it() {
    let machine = Machine::new("peak");
    let mut run = machine.start(&asks("job", 4), "begin; wait_for end");
    machine.until_has("began");
    let group = machine.group("job");
    for anon in [100, 7000, 50] {
        let stat = group.join("memory.stat");
        write_whole(&stat, &self::stat(anon));
        let mut reads = reads_of(&stat);
        reads.read_events_blocking(&mut [0; 4096]).unwrap();
    }
    machine.put("end", "");
    run.ends_with(0);
    assert_eq!(machine.text("peak-job"), "Some(7003) Some(4096)");
}

/// What a job's script says of its own group, as the kernel would.
/// `holds` returns once its starter has read the figures, or a job that ends
/// at once could be gone unread. Its `memory.events`, which a starter reads
/// last, is a pipe for two readings: the second began after the first ended.
const HOLDS: &str = r#"
G="$D/cgroup/$AHJO_STARTER_GROUP"
holds() {
    printf 'anon %s\nshmem 0\nkernel 0\nfile_mapped %s\n' "$1" "$2" > "$G/stat.new"
    echo "$3" > "$G/peak.new"
    mv "$G/peak.new" "$G/memory.peak"; mv "$G/stat.new" "$G/memory.stat"
    mkfifo "$G/one" "$G/two"; : > "$G/none"; mv "$G/one" "$G/memory.events"
    read_then two; read_then none
}
read_then() { exec 4> "$G/memory.events"; mv "$G/$1" "$G/memory.events"; exec 4>&-; }
"#;

const PROJECT: &str = "/w/x";
const MIB: u64 = 1 << 20;

/// A job of the project `/w/x` that says so much of what it needs.
fn declares(claim: &str, hold: Option<u64>, ceiling: Option<u64>) -> Asks {
    Asks {
        project: Some(PROJECT.into()),
        declares: Some((hold, ceiling)),
        ..asks(claim, 0)
    }
}

/// Scenario 7.
#[test]
fn a_model_that_touches_far_more_than_it_holds_delays_no_build() {
    let machine = Machine::new("model");
    let model = declares("model", Some(400 * MIB), Some(16 * GIB));
    let script = format!(
        "{HOLDS} holds {} {} {}; begin; wait_for end",
        390 * MIB,
        15 * GIB,
        15 * GIB
    );
    let mut model = machine.start(&model, &script);
    machine.until_has("began");
    let grant = machine.ledger().granted.remove(0);
    let needs = (grant.needs.hold, grant.needs.ceiling);
    assert_eq!(needs, (400 * MIB, 16 * GIB));
    assert_eq!(
        machine.text("described"),
        format!("host-model.scope sh {}", 16 * GIB)
    );

    let builds = ["one", "two"].map(|claim| {
        let script = format!("touch \"$D/{claim}\"; wait_for end");
        machine.start(&asks(claim, 7), &script)
    });
    machine.until_has("one");
    machine.until_has("two");
    for claim in ["one", "two"] {
        let waited = |event: &ClaimEvent| matches!(event, ClaimEvent::Waited { .. });
        assert!(!machine.events(claim).iter().any(waited), "{claim}");
    }
    machine.put("end", "");
    model.ends_with(0);
    for mut build in builds {
        build.ends_with(0);
    }
}

fn hold_of(machine: &Machine, asks: &Asks) -> u64 {
    machine.host.needs(&asker(asks)).0.hold
}

/// Scenario 13, without the installed command. The test is the meter.
#[test]
fn a_second_job_of_a_measured_kind_is_given_what_its_kind_held() {
    let machine = Machine::new("measured");
    for file in ["claims.jsonl", "groups.jsonl"] {
        machine.put(file, "");
    }
    machine.host.make_estimates().unwrap();
    let kind = declares("next", None, None);
    assert_eq!(hold_of(&machine, &kind), 16 * GIB, "nothing is known yet");
    let began = now_ms();
    let holds = |gib| format!("{HOLDS} holds {0} 0 {0}; begin; wait_for end", gib * GIB);
    for claim in ["a", "b", "c", "killed"] {
        let gib = if claim == "killed" { 3 } else { 2 };
        let mut run = machine.start(&declares(claim, None, None), &holds(gib));
        machine.until_has("began");
        if claim == "killed" {
            run.child.kill().unwrap();
            run.ends();
        }
        machine.put("end", "");
        run.until_nothing_is_left();
        run.ends();
        machine.passes();
        for file in ["began", "end"] {
            std::fs::remove_file(machine.dir.join(file)).unwrap();
        }
        // The meter saw no sample of the first.
        machine.meters(claim, began, (claim != "a").then_some(gib * GIB));
    }

    let private = PrivateList {
        list: Some(machine.dir.join("private.json")),
        home: None,
    };
    machine.put("private.json", r#"{"roots": []}"#);
    let args = HeavyList {
        project: Some("x".into()),
        ..HeavyList::default()
    };
    let listed = history::show(Some(&machine.dir), &private, args, "n".into(), now_ms()).unwrap();
    let past = |claim: &str| listed.jobs.iter().find(|job| job.claim == claim).unwrap();
    for claim in ["a", "b", "c", "killed"] {
        let job = past(claim);
        assert_eq!(job.program.as_deref(), Some("job.sh"));
        assert!(job.waited_ms.is_some() && job.started_at.is_some() && job.ended_at.is_some());
    }
    // Their starters read more of them than the meter did.
    for claim in ["a", "b"] {
        assert_eq!(past(claim).held_at_least, Measured::Value(2 * GIB));
        assert_eq!(past(claim).touched, Measured::Value(2 * GIB));
    }
    assert_eq!(past("b").outcome, JobOutcome::Done);
    assert_eq!(past("killed").outcome, JobOutcome::NoEnd);
    assert_eq!(past("killed").held_at_least, Measured::Value(GIB));

    // Three were seen to their end by their starters.
    let quarter_more = |gib| gib * GIB + gib * GIB / 4;
    let mut next = machine.start(&kind, "begin; wait_for end");
    machine.until_has("began");
    let needs = machine.ledger().granted.remove(0).needs;
    assert_eq!((needs.hold, needs.ceiling), (quarter_more(2), 16 * GIB));

    // The killed one's end was seen by nobody, so they are made again.
    until("the estimates", || {
        hold_of(&machine, &kind) == quarter_more(3)
    });
    machine.put("end", "");
    next.ends_with(0);
    assert_eq!(hold_of(&machine, &kind), quarter_more(3));
}

#[test]
fn starters_that_end_at_once_each_add_their_job() {
    let machine = Machine::new("at-once");
    for file in ["claims.jsonl", "groups.jsonl"] {
        machine.put(file, "");
    }
    machine.host.make_estimates().unwrap();
    let claims = ["a", "b", "c", "d", "e", "f"];
    let runs = claims.map(|claim| {
        let asks = declares(claim, Some(GIB), None);
        let peak = if claim == "d" { 4 } else { 1 };
        let holds = format!("{HOLDS} holds {} 0 {}", peak * GIB, peak * GIB);
        machine.start(
            &asks,
            &format!("{holds}; touch \"$D/{claim}\"; wait_for end"),
        )
    });
    claims.iter().for_each(|claim| machine.until_has(claim));
    machine.put("end", "");
    for mut run in runs {
        run.ends_with(0);
    }
    let estimates: serde_json::Value =
        serde_json::from_str(&machine.text("state/estimates.json")).unwrap();
    let kind = &estimates["kinds"][PROJECT]["job.sh"];
    assert_eq!(*kind, serde_json::json!({"jobs": 6, "most": 4 * GIB}));
}

#[test]
fn a_release_that_fails_does_not_change_how_the_job_ended() {
    let machine = Machine::new("release");
    let script = r#"begin; echo broken > "$D/state/ledger.json"; exit 4"#;
    machine.start(&asks("job", 4), script).ends_with(4);
    assert!(machine.text("said").contains("not in Host's ledger"));
}

#[test]
fn sccache_is_started_before_the_job_and_outside_it() {
    let machine = Machine::new("sccache");
    let program = machine.dir.join("sccache");
    let script = r#"#!/bin/sh
        [ -e "$AHJO_STARTER_DIR/described" ] && job=after || job=before
        echo "$UNIT $1 $job ${HOST_CLAIM-none}" >> "$AHJO_STARTER_DIR/served""#;
    ahjo_testkit::tmux::write_script(&program, script);
    let (held, port) = held_port();
    let asks = |claim| Asks {
        sccache: Some((program.clone(), port)),
        ..asks(claim, 4)
    };
    machine.start(&asks("job"), "exit 0").ends_with(0);
    let served = format!("sccache-{port}.scope --start-server before none\n");
    assert_eq!(machine.text("served"), served);

    // SAFETY: the socket is open.
    assert_eq!(unsafe { libc::listen(held.as_raw_fd(), 8) }, 0);
    machine.start(&asks("served"), "exit 0").ends_with(0);
    assert_eq!(machine.text("served"), served, "one answers already");
}

/// A port of this machine that nobody else can take and that answers nobody
/// until its socket is told to listen.
fn held_port() -> (OwnedFd, u16) {
    // SAFETY: the socket is new, and the address is there for the calls.
    unsafe {
        let kind = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
        let socket = libc::socket(libc::AF_INET, kind, 0);
        assert!(socket >= 0, "{}", std::io::Error::last_os_error());
        let socket = OwnedFd::from_raw_fd(socket);
        let mut address: libc::sockaddr_in = std::mem::zeroed();
        address.sin_family = libc::AF_INET as libc::sa_family_t;
        address.sin_addr.s_addr = u32::from(std::net::Ipv4Addr::LOCALHOST).to_be();
        let mut size = std::mem::size_of_val(&address) as libc::socklen_t;
        let at = (&raw mut address).cast::<libc::sockaddr>();
        assert_eq!(libc::bind(socket.as_raw_fd(), at, size), 0);
        assert_eq!(libc::getsockname(socket.as_raw_fd(), at, &mut size), 0);
        (socket, u16::from_be(address.sin_port))
    }
}

/// Runs a job and kills its starter before its `step`th system call from its
/// asking on. Where that was, by what it left; none when it got to its end.
fn killed_at(step: usize) -> Option<&'static str> {
    let machine = Machine::new("kill");
    let script = format!("{PRELUDE} begin; wait_for end");
    let mut command = machine.command(&asks("job", 16), &["sh", "-c", &script]);
    command.env(TRACED, "1");
    let mut run = machine.run(command);
    let pid = run.pid();
    let (mut steps, mut was_killed, mut since_began) = (0, false, 0);
    follow(&run.child, |_, _| {
        if steps == step {
            send(pid, libc::SIGKILL);
            was_killed = true;
        }
        steps += 1;
        // The job ends once its starter has gone round a few times beside it.
        since_began += usize::from(machine.has("began"));
        if since_began == 20 {
            machine.put("end", "");
        }
        ControlFlow::Continue(())
    });
    // `follow` has seen it end already.
    let _ = run.child.wait();
    if !was_killed {
        return None;
    }

    let at = format!("killed before call {step}");
    let left = machine.ledger();
    let was_told = machine.text("claims.jsonl").contains("released");
    until("the job to begin or everything to end", || {
        machine.has("began") || run.is_nothing_left()
    });
    let has_begun = machine.has("began");
    let had_ended = machine.has("end");
    if has_begun {
        until("a whole copy", || {
            serde_json::from_str::<Ledger>(&machine.text("ledger-at-start")).is_ok()
        });
        let ledger: Ledger = serde_json::from_str(&machine.text("ledger-at-start")).unwrap();
        assert!(ledger.granted[0].group.is_some(), "{at}: no grant");
        if !had_ended {
            machine.passes();
            assert_eq!(machine.granted(), ["job"], "{at}: it still runs");
            machine.put("end", "");
        }
    }
    run.until_nothing_is_left();
    assert_eq!(machine.has("began"), has_begun, "{at}");
    // Two that write, whatever there was to end.
    machine
        .host
        .reserve_card(Some(CardNeed::Whole))
        .unwrap_or_else(|error| panic!("{at}: {error}"));
    machine.passes();
    let ledger = machine.ledger();
    assert!(ledger.granted.is_empty() && ledger.ended.is_empty(), "{at}");
    let ends = machine.released("job").into_iter().collect::<Vec<_>>();
    let was_asked = !machine.events("job").is_empty();
    // The line may be there twice, by its contract.
    assert_eq!(!ends.is_empty(), was_asked, "{at}: {ends:?}");
    Some(match left.granted.first() {
        None if !was_asked => "before it asked",
        None if was_told => "after the release",
        None => "in the release",
        Some(grant) if grant.group.is_none() && !machine.has("appeared") => "before the scope",
        Some(grant) if grant.group.is_none() => "before the grant was confirmed",
        Some(_) if !has_begun => "before the gate opened",
        Some(_) if !had_ended => "while it ran",
        Some(_) => "before the release",
    })
}

/// Scenario 8, the starter.
#[test]
fn killed_at_any_step_a_starter_leaves_no_job_or_a_job_with_its_grant() {
    const THREADS: usize = 8;
    let left: Vec<&str> = std::thread::scope(|all| {
        let threads: Vec<_> = (0..THREADS)
            .map(|first| {
                all.spawn(move || {
                    let mut left = Vec::new();
                    let mut ends = 0;
                    // How often it looks before something comes about is
                    // not the same each time: some runs are shorter.
                    for step in (first..).step_by(THREADS) {
                        match killed_at(step) {
                            Some(at) => left.push(at),
                            None => ends += 1,
                        }
                        if ends == 3 {
                            return left;
                        }
                    }
                    unreachable!()
                })
            })
            .collect();
        let left = threads.into_iter().map(|thread| thread.join().unwrap());
        left.flatten().collect()
    });
    eprintln!("killed at {} steps", left.len());
    let met: BTreeSet<&str> = left.iter().copied().collect();
    for at in [
        "before it asked",
        "before the scope",
        "before the grant was confirmed",
        "before the gate opened",
        "while it ran",
        "before the release",
        "after the release",
    ] {
        let count = left.iter().filter(|left| **left == at).count();
        eprintln!("{at}: {count}");
        assert!(met.contains(at), "never {at}: {met:?}");
    }
}

#[test]
fn a_signal_is_told_as_a_shell_tells_it() {
    assert_eq!(Exit::Signal(libc::SIGTERM).code(), 143);
    assert_eq!(Exit::Code(3).code(), 3);
}
