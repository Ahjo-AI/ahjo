//! Host's admission ledger with real processes: each job that asks is this
//! test binary run again as [`child`], told what to do line by line. The
//! machine it asks for is made up: a cgroup tree of plain folders, and
//! readings a test writes.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::ops::ControlFlow;
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ahjo_admission::{CardNeed, Class, Needs, Refused, Settings, Shortfall};
use ahjo_host::admission::{
    Admission, Ages, Ask, Asker, Card, Change, Error, Figures, Ledger, Outcome, Pool, Readings,
    Repaired, Taken, Windows, clock_ms,
};
use ahjo_host_contract::claims::{self, ClaimEvent, ClaimLine, EndedBy, Refusal, WaitReason};
use ahjo_host_contract::record::{Measured, UserRef};
use inotify::{Inotify, WatchMask};
use serde::{Deserialize, Serialize};

mod processes;
use processes::{follow, until, write_whole};

const GIB: u64 = 1 << 30;
const MINUTE: u64 = 60_000;
const SLICE: &str = "jobs.slice";
const DIR: &str = "AHJO_ADMISSION_DIR";
const RULES: &str = "AHJO_ADMISSION_RULES";

/// What a test sets of the limits and the clock. By default nobody looks
/// again of themselves within a test's time: only the ledger wakes them.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Rules {
    pool: u64,
    windows_ramp_ms: u64,
    front_after_ms: u64,
    repeated_within_ms: u64,
    look_ms: u64,
    repeat_ms: u64,
}

const RULE: Rules = Rules {
    pool: 16 * GIB,
    windows_ramp_ms: 3 * MINUTE,
    front_after_ms: 60 * MINUTE,
    repeated_within_ms: 60 * MINUTE,
    look_ms: 10 * MINUTE,
    repeat_ms: 10 * MINUTE,
};

/// What the made up machine answers now.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Says {
    wsl: u64,
    windows: u64,
    card_free: u64,
}

const SAYS: Says = Says {
    wsl: 26 * GIB,
    windows: 12 * GIB,
    card_free: 14 * GIB,
};

/// The time of day, as the record's lines have it.
fn unix_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis() as u64
}

/// An age nothing reaches while a test runs, unless the test says that it
/// was at 0: that is this long ago already.
fn since_the_start() -> u64 {
    clock_ms()
}

fn taken<T>(value: T) -> Option<Taken<T>> {
    Some(Taken {
        at: clock_ms(),
        value,
    })
}

fn admission(dir: &Path, rules: &str) -> Admission {
    let rules: Rules = serde_json::from_slice(&std::fs::read(dir.join(rules)).unwrap()).unwrap();
    Admission {
        folder: dir.join("state"),
        record: dir.join("claims.jsonl"),
        cgroups: dir.join("cgroup"),
        job_slice: SLICE.into(),
        proc: "/proc".into(),
        limits: Settings {
            pool: rules.pool,
            wsl_total: 31 * GIB,
            wsl_floor: 8 * GIB,
            windows_floor: 4 * GIB,
            windows_ramp_ms: rules.windows_ramp_ms,
            all_core_jobs: 2,
            card_headroom: GIB / 2,
            front_after_ms: rules.front_after_ms,
            repeated_within_ms: rules.repeated_within_ms,
        },
        // Old readings are one test's own; a slow machine is no other's.
        ages: Ages {
            windows: 60 * MINUTE,
            card: 60 * MINUTE,
            pool: 60 * MINUTE,
            wsl: 60 * MINUTE,
        },
        meter_tells_within: Duration::ZERO,
        look_every: Duration::from_millis(rules.look_ms),
        repeat_every: Duration::from_millis(rules.repeat_ms),
        tell: |why| eprintln!("{why}"),
    }
}

/// Every group answers that it holds nothing yet.
fn readings(dir: &Path, ledger: &Ledger) -> Readings {
    // Nothing is given by a reading of the millisecond in which room was given
    // back, and a request that never waits would end there.
    let given_back_at = ledger.memory_given_back_at.max(ledger.card_given_back_at);
    while clock_ms() <= given_back_at {
        std::thread::sleep(Duration::from_micros(100));
    }
    let says: Says =
        serde_json::from_slice(&std::fs::read(dir.join("says.json")).unwrap()).unwrap();
    let held: BTreeMap<String, Option<u64>> = ledger
        .granted
        .iter()
        .filter(|grant| grant.group.is_some())
        .map(|grant| (grant.claim.clone(), Some(0)))
        .collect();
    Readings {
        windows: taken(Windows::Memory {
            total: 64 * GIB,
            available: says.windows,
        }),
        card: taken(Card {
            total: 16 * GIB,
            free: says.card_free,
        }),
        pool: taken(Pool { held, other: 0 }),
        wsl_available: taken(says.wsl),
        windows_asked: ahjo_host::admission::AskWindows::Anew,
        card_fails: None,
    }
}

fn memory(gib: u64) -> Needs {
    Needs {
        hold: gib * GIB,
        ceiling: gib * GIB,
        windows: 0,
        card: None,
        all_cores: false,
    }
}

fn on_card(hold: u64, card: CardNeed) -> Needs {
    Needs {
        card: Some(card),
        ..memory(hold)
    }
}

fn ask(claim: &str, class: Class, needs: Needs) -> Ask {
    Ask {
        claim: claim.into(),
        class,
        needs,
        from: None,
        unit: Some(format!("host-{claim}.scope")),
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

/// A line to a [`child`].
#[derive(Serialize, Deserialize)]
enum Say {
    Wait(String, Class, Needs),
    Confirm(String, PathBuf),
    Release(String, Option<i32>),
    GiveUp(String),
    /// Other room for the claim's job, in GiB: the hold, the card, and
    /// whether to wait for it.
    Change(String, Option<u64>, Option<u64>, bool),
    Repair,
    Open,
    Close,
    /// Heard while it waits.
    Stop,
    /// Asks for `Needs`, runs in a group of its own and ends. With a number,
    /// it stays until that many run at once or nobody waits.
    Run(String, Needs, Option<usize>),
}

fn group_path(claim: &str) -> PathBuf {
    Path::new(SLICE).join(format!("host-{claim}.scope"))
}

/// A group with a process in it, as cgroupfs shows it.
fn make_group(dir: &Path, claim: &str) -> PathBuf {
    let path = group_path(claim);
    let folder = dir.join("cgroup").join(&path);
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("cgroup.events"), "populated 1\nfrozen 0\n").unwrap();
    path
}

/// The kernel removes a group in one step; here its folder goes in one.
fn remove_group(dir: &Path, claim: &str) {
    let folder = dir.join("cgroup").join(group_path(claim));
    let aside = dir.join(format!("removed-{claim}"));
    if std::fs::rename(folder, &aside).is_ok() {
        std::fs::remove_dir_all(aside).unwrap();
    }
}

/// How many jobs ran at once after each start and end, as they counted it
/// themselves, apart from the ledger.
fn running(dir: &Path) -> Vec<usize> {
    let text = std::fs::read_to_string(dir.join("running")).unwrap_or_default();
    // The last line may be half written.
    let whole = text
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'));
    whole.map(|count| count.parse().unwrap()).collect()
}

fn count_running(dir: &Path, change: isize) {
    let mut options = std::fs::OpenOptions::new();
    let file = options.create(true).append(true).open(dir.join("running"));
    let mut file = file.unwrap();
    file.lock().unwrap();
    let last = running(dir).last().copied().unwrap_or(0);
    let count = last.checked_add_signed(change).unwrap();
    file.write_all(format!("{count}\n").as_bytes()).unwrap();
}

/// Not a test: what every asking process runs.
#[test]
#[ignore = "the other tests run it as processes of their own"]
fn child() {
    let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) else {
        return;
    };
    // The stopping signals reach this thread alone, as they do the only
    // thread of a process that starts a job.
    // SAFETY: the set is set up by the call that is given it.
    unsafe {
        let mut stops: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut stops);
        libc::sigaddset(&mut stops, libc::SIGTSTP);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &stops, std::ptr::null_mut());
    }
    processes::may_be_followed();
    let host = admission(&dir, &std::env::var(RULES).unwrap());
    let wait = |claim: &str, class, needs| {
        let stdin = std::io::stdin();
        let read = |ledger: &Ledger| {
            let mut reads = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(format!("reads-{claim}")))
                .unwrap();
            reads.write_all(b".").unwrap();
            readings(&dir, ledger)
        };
        host.wait(ask(claim, class, needs), read, Some(stdin.as_fd()))
    };
    let outcome = |outcome: Result<Outcome, Error>| match outcome {
        Ok(outcome) => said(&outcome),
        Err(error) => format!("error: {error}"),
    };
    let done = |done: Result<(), Error>| match done {
        Ok(()) => "done".to_owned(),
        Err(error) => format!("error: {error}"),
    };
    let mut line = String::new();
    loop {
        line.clear();
        if std::io::stdin().read_line(&mut line).unwrap() == 0 {
            return;
        }
        let reply = match serde_json::from_str(&line).unwrap() {
            Say::Wait(claim, class, needs) => outcome(wait(&claim, class, needs)),
            Say::Change(claim, hold, card, waits) => {
                let stdin = std::io::stdin();
                let change = change(&claim, hold, card);
                let read = |ledger: &Ledger| readings(&dir, ledger);
                outcome(host.change_room(change, waits, read, Some(stdin.as_fd())))
            }
            Say::Confirm(claim, path) => done(host.confirm(&claim, &path)),
            Say::Release(claim, exit) => done(host.release(&claim, exit, None)),
            Say::GiveUp(claim) => done(host.give_up(&claim)),
            Say::Repair => done(host.repair().map(|_| ())),
            Say::Open => done(host.open(SETTINGS)),
            Say::Close => done(host.close().map(|_| ())),
            Say::Stop => continue,
            Say::Run(claim, needs, together) => {
                assert_eq!(wait(&claim, Class::Agent, needs), Ok(Outcome::Granted));
                count_running(&dir, 1);
                let path = make_group(&dir, &claim);
                host.confirm(&claim, &path).unwrap();
                if let Some(together) = together {
                    until("the others", || {
                        running(&dir).last() == Some(&together)
                            || host.show().unwrap().ledger.waiting.is_empty()
                    });
                }
                count_running(&dir, -1);
                remove_group(&dir, &claim);
                done(host.release(&claim, Some(0), None))
            }
        };
        eprintln!("> {reply}");
    }
}

fn said(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Granted => "granted".into(),
        Outcome::Refused(short, _) => format!("refused: {}", told(short)),
        Outcome::NotYet(why) => format!("not yet: {why}"),
        Outcome::Stopped => "stopped".into(),
        Outcome::CardFails(why) => format!("the card fails: {why}"),
    }
}

fn change(claim: &str, hold: Option<u64>, card: Option<u64>) -> Change {
    Change {
        claim: claim.into(),
        hold: hold.map(|gib| gib * GIB),
        card: card.map(|gib| gib * GIB),
    }
}

fn told(short: &Shortfall) -> String {
    let available = short.available.map(|available| available / GIB);
    format!("{:?} {} of {available:?}", short.limit, short.needed / GIB)
}

struct Machine {
    dir: PathBuf,
    host: Admission,
}

impl Machine {
    fn new(label: &str, rules: Rules) -> Machine {
        let machine = Machine::without_ledger(label, rules);
        machine.host.create().unwrap();
        machine
    }

    fn without_ledger(label: &str, rules: Rules) -> Machine {
        let dir = ahjo_testkit::fresh_dir(&format!("admission-{label}"));
        let slice = dir.join("cgroup").join(SLICE);
        std::fs::create_dir_all(&slice).unwrap();
        std::fs::write(dir.join("cgroup/cgroup.procs"), "").unwrap();
        std::fs::write(slice.join("cgroup.events"), "populated 0\nfrozen 0\n").unwrap();
        write_rules(&dir, "rules.json", &rules);
        let host = admission(&dir, "rules.json");
        let machine = Machine { dir, host };
        machine.says(SAYS);
        machine
    }

    fn says(&self, says: Says) {
        let text = serde_json::to_string(&says).unwrap();
        write_whole(&self.dir.join("says.json"), &text);
    }

    /// A process that asks, by the machine's own rules.
    fn job(&self) -> Job {
        self.job_by("rules.json")
    }

    fn job_by(&self, rules: &str) -> Job {
        Job::of(self.command(rules).spawn().unwrap())
    }

    fn command(&self, rules: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["child", "--exact", "--ignored", "--nocapture"])
            .env(DIR, &self.dir)
            .env(RULES, rules)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            // A group with a parent in another is one Ctrl-Z can stop.
            .process_group(0);
        // SAFETY: only async-signal-safe calls between fork and exec. All its
        // threads begin with Ctrl-Z held off, and [`child`]'s takes it.
        unsafe {
            command.pre_exec(|| {
                let mut stops: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut stops);
                libc::sigaddset(&mut stops, libc::SIGTSTP);
                libc::sigprocmask(libc::SIG_BLOCK, &stops, std::ptr::null_mut());
                Ok(())
            });
        }
        command
    }

    /// A new process that waits for `needs`, once it has been told to.
    fn waits(&self, claim: &str, class: Class, needs: Needs) -> Job {
        let mut job = self.job();
        job.asks(claim, class, needs);
        self.until_waiting(claim);
        job
    }

    /// A new process given room for `needs` at once.
    fn gets(&self, claim: &str, class: Class, needs: Needs) -> Job {
        let mut job = self.job();
        job.asks(claim, class, needs);
        assert_eq!(job.reply(), "granted", "{claim}");
        job
    }

    /// This process's own request, answered without waiting.
    fn asks_itself(&self, claim: &str, needs: Needs) -> Result<Outcome, Error> {
        let read = |ledger: &Ledger| readings(&self.dir, ledger);
        // Its other end is closed, so it never waits.
        let (stop, _) = std::os::unix::net::UnixStream::pair().unwrap();
        let ask = ask(claim, Class::Agent, needs);
        self.host.wait(ask, read, Some(stop.as_fd()))
    }

    /// A change this process asks for, which does not wait.
    fn changes(&self, claim: &str, hold: Option<u64>, card: Option<u64>) -> String {
        let read = |ledger: &Ledger| readings(&self.dir, ledger);
        let outcome = self
            .host
            .change_room(change(claim, hold, card), false, read, None);
        said(&outcome.unwrap())
    }

    /// A new process that waits for a change.
    fn waits_to_change(&self, claim: &str, hold: Option<u64>, card: Option<u64>) -> Job {
        let mut job = self.job();
        job.say(&Say::Change(claim.into(), hold, card, true));
        self.until_waiting(claim);
        job
    }

    /// What the claim's job has now: the hold and the card, in GiB.
    fn has(&self, claim: &str) -> (u64, Option<CardNeed>) {
        let granted = self.ledger().granted;
        let grant = granted.iter().find(|grant| grant.claim == claim).unwrap();
        let card = grant.needs.card.map(|card| match card {
            CardNeed::Memory(memory) => CardNeed::Memory(memory / GIB),
            CardNeed::Whole => CardNeed::Whole,
        });
        (grant.needs.hold / GIB, card)
    }

    /// What the record says of a claim's changes: the holds, in GiB.
    fn changed(&self, claim: &str) -> Vec<(u64, u64)> {
        let events = self.events(claim).into_iter();
        events
            .filter_map(|event| match event {
                ClaimEvent::Changed { from, to, .. } => {
                    Some((from.wsl_memory / GIB, to.wsl_memory / GIB))
                }
                _ => None,
            })
            .collect()
    }

    fn takes(&self, claim: &str, needs: Needs) {
        assert_eq!(self.asks_itself(claim, needs), Ok(Outcome::Granted));
    }

    fn until_waiting(&self, claim: &str) {
        until(&format!("{claim} to wait"), || {
            let ledger = self.ledger();
            let is_waiting = ledger
                .waiting
                .iter()
                .any(|w| w.claim == claim && !w.waited_for.is_empty());
            // And the record says so.
            is_waiting && ledger.unwritten.is_empty()
        });
    }

    /// Changes the ledger as nobody else does, to have a time pass.
    fn edit(&self, change: impl FnOnce(&mut Ledger)) {
        let lock = std::fs::File::open(self.dir.join("state/ledger.lock")).unwrap();
        lock.lock().unwrap();
        let mut ledger = self.ledger();
        change(&mut ledger);
        let text = serde_json::to_string(&ledger).unwrap();
        write_whole(&self.dir.join("state/ledger.json"), &text);
    }

    /// The one waiting request has waited since the machine started.
    fn comes_to_the_front(&self, claim: &str) {
        self.edit(|ledger| {
            let mut waiting = ledger.waiting.iter_mut();
            waiting.find(|w| w.claim == claim).unwrap().asked_at = 0;
        });
    }

    fn ledger(&self) -> Ledger {
        self.host.show().unwrap().ledger
    }

    fn granted(&self) -> Vec<String> {
        let ledger = self.ledger();
        ledger
            .granted
            .into_iter()
            .map(|grant| grant.claim)
            .collect()
    }

    /// Any transaction: whoever comes next clears away what is over.
    fn passes(&self) {
        self.host.reserve_card(self.ledger().card_reserved).unwrap();
    }

    fn record(&self) -> Vec<ClaimLine> {
        let text = std::fs::read_to_string(self.dir.join("claims.jsonl")).unwrap_or_default();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
            .collect()
    }

    /// What the record says of a claim, without its asking.
    fn events(&self, claim: &str) -> Vec<ClaimEvent> {
        let lines = self.record().into_iter();
        lines
            .filter(|line| line.claim == claim)
            .map(|line| line.event)
            .filter(|event| !matches!(event, ClaimEvent::Asked(_)))
            .collect()
    }

    /// Why a claim waited, as the record says, and whether behind another.
    fn waited_for(&self, claim: &str) -> Vec<(WaitReason, bool)> {
        let events = self.events(claim).into_iter();
        events
            .filter_map(|event| match event {
                ClaimEvent::Waited {
                    reason,
                    behind_another,
                    ..
                } => Some((reason, behind_another)),
                _ => None,
            })
            .collect()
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
}

impl Drop for Machine {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn write_rules(dir: &Path, file: &str, rules: &Rules) {
    write_whole(&dir.join(file), &serde_json::to_string(rules).unwrap());
}

struct Job {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<String>,
}

impl Job {
    fn of(mut child: Child) -> Job {
        let (tell, replies) = channel();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        std::thread::spawn(move || {
            for line in stderr.lines() {
                let line = line.unwrap();
                match line.strip_prefix("> ") {
                    Some(reply) => drop(tell.send(reply.to_owned())),
                    None => eprintln!("child: {line}"),
                }
            }
        });
        Job {
            stdin: child.stdin.take().unwrap(),
            child,
            replies,
        }
    }

    fn say(&mut self, say: &Say) {
        writeln!(self.stdin, "{}", serde_json::to_string(say).unwrap()).unwrap();
    }

    fn asks(&mut self, claim: &str, class: Class, needs: Needs) {
        self.say(&Say::Wait(claim.into(), class, needs));
    }

    #[track_caller]
    fn reply(&self) -> String {
        let most = ahjo_testkit::timeout(Duration::from_secs(30));
        self.replies.recv_timeout(most).expect("an answer")
    }

    #[track_caller]
    fn does(&mut self, say: Say) {
        self.say(&say);
        assert_eq!(self.reply(), "done");
    }

    fn has_no_reply(&self) -> bool {
        self.replies.try_recv().is_err()
    }

    fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    fn signal(&self, signal: i32) {
        // SAFETY: a child that has not been waited for keeps its pid.
        assert_eq!(unsafe { libc::kill(self.pid(), signal) }, 0);
    }

    /// Ctrl-Z, and it has stopped.
    fn stops(&self) {
        self.signal(libc::SIGTSTP);
        self.until_stopped();
    }

    fn until_stopped(&self) {
        until("a process to stop", || {
            let stat = std::fs::read_to_string(format!("/proc/{}/stat", self.pid())).unwrap();
            stat.rsplit(") ").next().unwrap().starts_with('T')
        });
    }

    fn dies(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// The scenarios of Host's design, by their numbers there.

/// Scenario 1.
#[test]
fn a_request_above_the_machine_is_refused_with_the_numbers_and_delays_nobody() {
    let machine = Machine::new("above", RULE);
    machine.takes("most", memory(14));
    let waiting = machine.waits("waits", Class::Agent, memory(4));
    let mut huge = machine.job();
    huge.asks("huge", Class::User, memory(17));
    assert_eq!(huge.reply(), "refused: Pool 17 of Some(16)");
    drop(machine.gets("small", Class::Agent, memory(2)));
    assert!(waiting.has_no_reply());
    let refused = machine.events("huge");
    let [
        ClaimEvent::Refused {
            why: Refusal::AboveMachineLimit,
            limit: Some(WaitReason::Pool),
            numbers: Some(numbers),
        },
    ] = refused.as_slice()
    else {
        panic!("{refused:?}");
    };
    assert_eq!(numbers.needed, 17 * GIB);
    assert_eq!(numbers.available, 16 * GIB as i64);
}

/// Scenario 2. Nobody looks again of themselves here, so the large one starts in the
/// decision the room it needs woke it for.
#[test]
fn small_jobs_pass_a_large_one_that_starts_once_it_fits() {
    let machine = Machine::new("passed", RULE);
    machine.takes("first", memory(8));
    let large = machine.waits("large", Class::Agent, memory(10));
    let mut small: Vec<Job> = (0..4)
        .map(|n| machine.gets(&format!("small{n}"), Class::Agent, memory(2)))
        .collect();
    machine.host.give_up("first").unwrap();
    small[0].does(Say::GiveUp("small0".into()));
    assert_eq!(large.reply(), "granted");
    assert_eq!(machine.waited_for("large"), [(WaitReason::Pool, false)]);
    let lines = machine.record();
    let granted = lines
        .iter()
        .position(|line| line.claim == "large" && matches!(line.event, ClaimEvent::Granted { .. }));
    let gave_up = lines.iter().position(|line| {
        line.claim == "small0" && matches!(line.event, ClaimEvent::Released { .. })
    });
    assert_eq!(granted.unwrap(), gave_up.unwrap() + 1);
}

/// Scenario 3.
#[test]
fn a_request_agents_leave_no_room_for_holds_nobody_up_and_is_refused_in_time() {
    let rules = Rules {
        front_after_ms: since_the_start(),
        look_ms: 20,
        ..RULE
    };
    let machine = Machine::new("agents-hold", rules);
    machine.says(Says {
        wsl: 10 * GIB,
        ..SAYS
    });
    let large = machine.waits("large", Class::Agent, memory(4));
    drop(machine.gets("small", Class::Agent, memory(1)));
    assert!(large.has_no_reply());
    machine.comes_to_the_front("large");
    assert_eq!(large.reply(), "refused: WslFloor 12 of Some(10)");
    let events = machine.events("large");
    assert!(
        matches!(
            events.as_slice(),
            [
                ClaimEvent::Waited { .. },
                ClaimEvent::Refused {
                    why: Refusal::DoesNotFitAlone,
                    limit: Some(WaitReason::WslFloor),
                    numbers: Some(_),
                }
            ]
        ),
        "{events:?}"
    );
}

fn at_the_front_rules() -> Rules {
    Rules {
        front_after_ms: since_the_start(),
        look_ms: 30,
        repeat_ms: 60,
        ..RULE
    }
}

/// A large request that has come to the front behind a job of 8 GiB.
fn at_the_front(machine: &Machine) -> Job {
    machine.takes("first", memory(8));
    let large = machine.waits("large", Class::Agent, memory(14));
    machine.comes_to_the_front("large");
    large
}

/// Scenario 4, while it runs.
#[test]
fn a_request_that_waited_long_starts_before_later_ones_of_its_class() {
    let machine = Machine::new("front", at_the_front_rules());
    let mut large = at_the_front(&machine);
    let small = machine.waits("small", Class::Agent, memory(4));
    assert_eq!(machine.waited_for("small"), [(WaitReason::Pool, true)]);
    machine.host.give_up("first").unwrap();
    assert_eq!(large.reply(), "granted");
    assert!(small.has_no_reply());
    large.does(Say::GiveUp("large".into()));
    assert_eq!(small.reply(), "granted");
}

/// Scenario 4, once its process is stopped.
#[test]
fn a_request_whose_process_is_stopped_is_passed_over_in_time() {
    let machine = Machine::new(
        "stopped",
        Rules {
            repeated_within_ms: since_the_start(),
            ..at_the_front_rules()
        },
    );
    let large = at_the_front(&machine);
    let small = machine.waits("small", Class::Agent, memory(4));
    assert_eq!(machine.waited_for("small"), [(WaitReason::Pool, true)]);
    large.stops();
    assert!(small.has_no_reply());
    machine.edit(|ledger| ledger.waiting[0].repeated_at = 0);
    assert_eq!(small.reply(), "granted");
    let ledger = machine.ledger();
    assert_eq!(ledger.waiting[0].claim, "large");
    assert_eq!(ledger.waiting[0].repeated_at, 0, "it says nothing");
    // It keeps its place, and has it again once it goes on.
    large.signal(libc::SIGCONT);
    until("it to say it still waits", || {
        machine.ledger().waiting[0].repeated_at > ledger.waiting[0].repeated_at
    });
}

/// Scenario 5.
#[test]
fn the_users_request_starts_before_an_agents_at_the_front() {
    let machine = Machine::new("user-first", at_the_front_rules());
    let large = at_the_front(&machine);
    let agents = machine.waits("agents", Class::Agent, memory(4));
    drop(machine.gets("users", Class::User, memory(4)));
    assert!(large.has_no_reply() && agents.has_no_reply());
}

/// Scenario 6.
#[test]
fn a_card_job_that_waits_for_memory_leaves_the_card_to_others() {
    let machine = Machine::new("card-free", RULE);
    machine.takes("memory", memory(14));
    let large = on_card(4, CardNeed::Memory(10 * GIB));
    let large = machine.waits("large", Class::Agent, large);
    let small = on_card(1, CardNeed::Memory(12 * GIB));
    let _small = machine.gets("small", Class::Agent, small);
    assert!(large.has_no_reply());
    assert_eq!(machine.waited_for("large"), [(WaitReason::Pool, false)]);
}

/// Scenario 8, the ledger. Whoever waits is told too.
#[test]
fn a_ledger_that_cannot_be_read_refuses_everyone_and_is_left_as_it_is() {
    let machine = Machine::new("broken", RULE);
    machine.takes("runs", on_card(8, CardNeed::Memory(GIB)));
    let mut waited = machine.waits("waited", Class::Agent, memory(10));
    let file = machine.dir.join("state/ledger.json");
    let whole = std::fs::read(&file).unwrap();
    waited.dies();
    let value: serde_json::Value = serde_json::from_slice(&whole).unwrap();
    let changed = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut other = value.clone();
        change(&mut other);
        other.to_string().into_bytes()
    };
    let newer = changed(&|ledger| ledger["version"] = 6.into());
    let twice = changed(&|ledger| {
        let grant = ledger["granted"][0].clone();
        ledger["granted"].as_array_mut().unwrap().push(grant);
    });
    let endless = changed(&|ledger| ledger["granted"][0]["needs"]["hold"] = u64::MAX.into());
    let card = changed(&|ledger| ledger["card_shared"] = 1.into());
    let unknown = changed(&|ledger| ledger["more"] = 1.into());
    let freed = changed(&|ledger| ledger["freed"] = u64::MAX.into());

    let refuses = |bytes: &[u8], what: &str| {
        let before = std::fs::read(machine.dir.join("claims.jsonl")).unwrap();
        std::fs::write(&file, bytes).unwrap();
        let error = machine.asks_itself("new", memory(1)).unwrap_err();
        assert!(machine.host.give_up("runs").is_err(), "{what}");
        assert!(machine.host.create().is_err(), "{what}");
        assert_eq!(std::fs::read(&file).unwrap(), bytes, "{what}");
        let after = std::fs::read(machine.dir.join("claims.jsonl")).unwrap();
        assert_eq!(after, before, "{what}");
        error
    };
    for length in (0..whole.len()).step_by(7) {
        let error = refuses(&whole[..length], &format!("cut at {length}"));
        assert!(matches!(error, Error::Broken { .. }), "{error}");
    }
    for (bytes, what) in [
        (&twice, "twice"),
        (&endless, "endless"),
        (&card, "card"),
        (&unknown, "unknown"),
        (&freed, "freed"),
    ] {
        let error = refuses(bytes, what);
        assert!(matches!(error, Error::Broken { .. }), "{what}: {error}");
    }
    let error = refuses(&newer, "newer");
    assert!(
        matches!(error, Error::OtherVersion { version: 6, .. }),
        "{error}"
    );
    std::fs::write(&file, &whole).unwrap();
    machine.passes();

    // Whoever waits is told once it is there.
    let waits = machine.waits("waits", Class::Agent, memory(10));
    let beside = machine.dir.join("state/other");
    std::fs::write(&beside, &newer).unwrap();
    std::fs::rename(&beside, &file).unwrap();
    assert!(
        waits
            .reply()
            .starts_with("error: Host's ledger is of version 6")
    );
    std::fs::remove_file(&file).unwrap();
    let mut job = machine.job();
    job.asks("new", Class::User, memory(1));
    assert!(job.reply().starts_with("error: Host's ledger is not there"));
    assert!(!file.exists());
}

/// Scenario 10. The pool has room for all three; the floor does not.
#[test]
fn promises_not_yet_used_count_against_the_floor() {
    let rules = Rules {
        pool: 23 * GIB,
        ..RULE
    };
    let machine = Machine::new("promised", rules);
    let _first = machine.gets("first", Class::Agent, memory(7));
    let mut second = machine.gets("second", Class::Agent, memory(7));
    let third = machine.waits("third", Class::Agent, memory(5));
    let events = machine.events("third");
    let [
        ClaimEvent::Waited {
            reason: WaitReason::WslFloor,
            numbers: Some(numbers),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!(numbers.needed, (8 + 7 + 7 + 5) * GIB);
    assert_eq!(numbers.available, 26 * GIB as i64);
    second.does(Say::GiveUp("second".into()));
    assert_eq!(third.reply(), "granted");
}

/// Scenario 12.
#[test]
fn a_reserved_card_goes_to_no_new_job_and_running_ones_finish() {
    let machine = Machine::new("reserved", RULE);
    let part = on_card(1, CardNeed::Memory(2 * GIB));
    let mut runs = machine.gets("runs", Class::Agent, part.clone());
    let path = make_group(&machine.dir, "runs");
    runs.does(Say::Confirm("runs".into(), path));
    machine.host.reserve_card(Some(CardNeed::Whole)).unwrap();
    // It is the ledger's, not a process's: every process here is a new one.
    let waits = machine.waits("waits", Class::User, part);
    assert_eq!(
        machine.waited_for("waits"),
        [(WaitReason::GpuReservation, false)]
    );
    drop(machine.gets("no-card", Class::CanWait, memory(1)));
    remove_group(&machine.dir, "runs");
    runs.does(Say::Release("runs".into(), Some(0)));
    assert_eq!(machine.released("runs"), [(Some(0), Some(EndedBy::Itself))]);
    assert_eq!(
        machine.ledger().card_reserved,
        Some(CardNeed::Whole),
        "it stays"
    );
    assert!(waits.has_no_reply());
    machine.host.reserve_card(None).unwrap();
    assert_eq!(waits.reply(), "granted");
}

// Many at once, and what is written while nothing changes.

#[test]
fn twenty_asking_at_once_never_pass_the_limits() {
    let machine = Machine::new("twenty", RULE);
    let lock = machine.dir.join("state/ledger.lock");
    let inode = std::fs::metadata(&lock).unwrap().ino();
    machine.takes("all", memory(16));
    let mut jobs: Vec<Job> = (0..20).map(|_| machine.job()).collect();
    for (n, job) in jobs.iter_mut().enumerate() {
        job.say(&Say::Run(format!("job{n}"), memory(3), Some(5)));
    }
    until("all to wait", || machine.ledger().waiting.len() == 20);
    machine.host.give_up("all").unwrap();
    for job in &jobs {
        assert_eq!(job.reply(), "done");
    }
    let counts = running(&machine.dir);
    assert_eq!(counts.len(), 2 * 20);
    assert_eq!(counts.iter().max(), Some(&5), "5 of 3 GiB fit in 16");
    for n in 0..20 {
        let ended = [(Some(0), Some(EndedBy::Itself))];
        assert_eq!(machine.released(&format!("job{n}")), ended);
    }
    let ledger = machine.ledger();
    assert!(ledger.granted.is_empty() && ledger.ended.is_empty());
    assert_eq!(std::fs::metadata(&lock).unwrap().ino(), inode);
}

#[test]
fn those_who_wait_write_nothing_but_their_repeat() {
    let rules = Rules {
        look_ms: 10,
        repeat_ms: 400,
        ..RULE
    };
    let machine = Machine::new("quiet", rules.clone());
    machine.takes("all", memory(16));
    let _jobs: Vec<Job> = (0..3)
        .map(|n| machine.waits(&format!("job{n}"), Class::Agent, memory(4)))
        .collect();
    until("the record to have it all", || {
        machine.ledger().unwritten.is_empty()
    });

    let mut writes = Inotify::init().unwrap();
    let state = machine.dir.join("state");
    let mask = WatchMask::MOVED_TO | WatchMask::CLOSE_WRITE;
    writes.watches().add(&state, mask).unwrap();
    let began = Instant::now();
    let record = std::fs::read(machine.dir.join("claims.jsonl")).unwrap();
    let mut before = machine.ledger();
    let mut last: Vec<u64> = before.waiting.iter().map(|w| w.repeated_at).collect();
    let mut repeats = [0; 3];
    until("three repeats of each", || {
        for (n, waiting) in machine.ledger().waiting.iter().enumerate() {
            repeats[n] += u64::from(waiting.repeated_at != last[n]);
            last[n] = waiting.repeated_at;
        }
        repeats.iter().all(|repeats| *repeats >= 3)
    });
    let mut after = machine.ledger();
    let took = began.elapsed().as_millis() as u64;
    let mut buffer = [0; 64 * 1024];
    let replaced = writes
        .read_events(&mut buffer)
        .unwrap()
        .filter(|event| event.name.is_some_and(|name| name == "ledger.json"))
        .count() as u64;
    let most = 3 * (took / rules.repeat_ms + 2);
    assert!(replaced <= most, "{replaced} writes in {took} ms");
    for ledger in [&mut before, &mut after] {
        ledger.waiting.iter_mut().for_each(|w| w.repeated_at = 0);
    }
    assert_eq!(after, before);
    let now = std::fs::read(machine.dir.join("claims.jsonl")).unwrap();
    assert_eq!(now, record);
}

#[test]
fn those_who_wait_wake_when_room_is_freed_and_not_for_a_repeat() {
    let machine = Machine::new("wakes", RULE);
    let often = Rules {
        look_ms: 5,
        repeat_ms: 5,
        ..RULE
    };
    write_rules(&machine.dir, "often.json", &often);
    machine.takes("all", memory(16));
    let quiet = machine.waits("quiet", Class::Agent, memory(4));
    let mut busy = machine.job_by("often.json");
    busy.asks("busy", Class::Agent, memory(4));
    machine.until_waiting("busy");
    let (mut last, mut repeats) = (0, 0);
    until("the other to repeat itself", || {
        let repeated_at = machine.ledger().waiting[1].repeated_at;
        repeats += u32::from(repeated_at != last);
        last = repeated_at;
        repeats > 10
    });
    let reads = || {
        std::fs::read(machine.dir.join("reads-quiet"))
            .unwrap()
            .len()
    };
    assert_eq!(reads(), 1, "as it asked");
    machine.host.give_up("all").unwrap();
    assert_eq!(quiet.reply(), "granted");
    assert_eq!(busy.reply(), "granted");
    // Twice, had it read in the millisecond in which the room came free.
    assert!((2..=3).contains(&reads()), "{}", reads());
}

#[test]
fn a_request_told_to_stop_is_taken_back() {
    let machine = Machine::new("told", RULE);
    machine.takes("all", memory(16));
    let mut job = machine.waits("job", Class::Agent, memory(4));
    job.say(&Say::Stop);
    assert_eq!(job.reply(), "stopped");
    assert!(machine.ledger().waiting.is_empty());
    let events = machine.events("job");
    assert!(
        matches!(
            events.last(),
            Some(ClaimEvent::Refused {
                why: Refusal::AskerGaveUp,
                ..
            })
        ),
        "{events:?}"
    );
}

// Who holds a grant.

#[test]
fn a_killed_starter_leaves_its_grant_to_the_group_and_its_plan_to_nobody() {
    let machine = Machine::new("killed", RULE);
    let mut planned = machine.gets("planned", Class::Agent, memory(4));
    let mut runs = machine.gets("runs", Class::Agent, memory(4));
    let path = make_group(&machine.dir, "runs");
    runs.does(Say::Confirm("runs".into(), path));
    let mut waits = machine.waits("waits", Class::Agent, memory(10));
    for job in [&mut planned, &mut runs, &mut waits] {
        job.dies();
    }
    machine.passes();
    assert_eq!(machine.granted(), ["runs"], "its group lives");
    assert!(machine.ledger().waiting.is_empty());
    let unknown = [(None, Some(EndedBy::Unknown))];
    assert_eq!(machine.released("planned"), unknown);
    assert!(machine.released("runs").is_empty());
    let events = machine.events("waits");
    let gone = |event: &ClaimEvent| matches!(event, ClaimEvent::Refused { why, .. } if *why == Refusal::AskerGone);
    assert!(events.last().is_some_and(gone), "{events:?}");

    let events = machine
        .dir
        .join("cgroup")
        .join(group_path("runs"))
        .join("cgroup.events");
    std::fs::write(events, "populated 0\nfrozen 0\n").unwrap();
    machine.passes();
    machine.passes();
    assert!(machine.granted().is_empty(), "nothing is left in it");
    assert_eq!(machine.released("runs"), unknown, "told once");
}

/// A starter killed and not yet waited for by its parent is gone too.
#[test]
fn a_starter_nobody_has_waited_for_holds_nothing() {
    let machine = Machine::new("zombie", RULE);
    let planned = machine.gets("planned", Class::Agent, memory(4));
    planned.signal(libc::SIGKILL);
    until("its plan to end", || {
        machine.passes();
        machine.granted().is_empty()
    });
}

#[test]
fn an_ended_job_frees_its_room_at_once_and_its_starter_says_how_it_ended() {
    let machine = Machine::new("ended", RULE);
    let mut runs = machine.gets("runs", Class::Agent, memory(10));
    // No group yet, or none with a process in it: nothing is confirmed.
    let path = group_path("runs");
    runs.say(&Say::Confirm("runs".into(), path));
    assert!(runs.reply().contains("has no group"));
    let path = make_group(&machine.dir, "runs");
    runs.does(Say::Confirm("runs".into(), path));
    runs.say(&Say::Release("runs".into(), Some(0)));
    assert!(runs.reply().contains("still runs"));
    runs.say(&Say::GiveUp("runs".into()));
    assert!(runs.reply().contains("nothing to give up"));
    remove_group(&machine.dir, "runs");
    drop(machine.gets("next", Class::Agent, memory(10)));
    assert!(machine.released("runs").is_empty());
    runs.does(Say::Release("runs".into(), Some(3)));
    assert_eq!(machine.released("runs"), [(Some(3), Some(EndedBy::Itself))]);
}

/// The process table and boot a test makes up: this process, started at
/// `started`.
fn made_up_proc(dir: &Path, boot: &str, started: u64) -> PathBuf {
    let proc = dir.join("proc");
    let own = proc.join(std::process::id().to_string());
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(proc.join("self")).unwrap();
    std::fs::create_dir_all(proc.join("sys/kernel/random")).unwrap();
    std::fs::write(proc.join("sys/kernel/random/boot_id"), format!("{boot}\n")).unwrap();
    let between = vec!["0"; 18].join(" ");
    let stat = format!("1 (a (b) c) S {between} {started} 0\n");
    std::fs::write(own.join("stat"), stat).unwrap();
    proc
}

#[test]
fn a_pid_given_again_and_another_boot_hold_nothing() {
    let mut machine = Machine::new("again", RULE);
    machine.host.proc = made_up_proc(&machine.dir, "boot-1", 100);
    machine.takes("planned", memory(4));
    machine.passes();
    assert_eq!(machine.granted(), ["planned"]);
    made_up_proc(&machine.dir, "boot-1", 200);
    machine.passes();
    assert!(machine.granted().is_empty(), "another process has its pid");

    machine.takes("planned-too", memory(4));
    machine.takes("runs", memory(4));
    let path = make_group(&machine.dir, "runs");
    machine.host.confirm("runs", &path).unwrap();
    made_up_proc(&machine.dir, "boot-2", 200);
    machine.passes();
    // Its path and inode are there, and its starter's pid and start time.
    assert!(machine.granted().is_empty(), "the machine started again");
    assert_eq!(machine.released("runs"), [(None, Some(EndedBy::Unknown))]);
}

/// The same path made again is another group.
#[test]
fn a_group_made_again_at_the_same_path_holds_nothing() {
    let machine = Machine::new("inode", RULE);
    machine.takes("runs", memory(4));
    let path = make_group(&machine.dir, "runs");
    machine.host.confirm("runs", &path).unwrap();
    let folder = machine.dir.join("cgroup").join(&path);
    // Kept aside, so that its inode is not the new one's.
    std::fs::rename(&folder, machine.dir.join("aside")).unwrap();
    make_group(&machine.dir, "runs");
    machine.passes();
    assert!(machine.granted().is_empty());
}

#[test]
fn a_grant_that_cannot_be_told_to_be_over_stays_and_is_shown() {
    let machine = Machine::new("untold", RULE);
    machine.takes("runs", memory(12));
    let path = make_group(&machine.dir, "runs");
    machine.host.confirm("runs", &path).unwrap();
    let events = machine.dir.join("cgroup").join(&path).join("cgroup.events");
    std::fs::remove_file(events).unwrap();
    let stays = |why: &str| {
        machine.passes();
        let shown = machine.host.show().unwrap();
        assert_eq!(shown.ledger.granted.len(), 1);
        let [(claim, told)] = shown.cannot_tell.as_slice() else {
            panic!("{shown:?}");
        };
        assert!(claim == "runs" && told.contains(why), "{told}");
    };
    stays("cgroup.events");
    // The whole tree gone is no word on any group in it.
    std::fs::rename(machine.dir.join("cgroup"), machine.dir.join("aside")).unwrap();
    stays("no cgroup tree");
}

#[test]
fn limits_lowered_under_running_grants_only_hold_back_new_ones() {
    let machine = Machine::new("lowered", RULE);
    let mut runs = machine.gets("runs", Class::Agent, memory(14));
    let lower = Rules {
        pool: 8 * GIB,
        ..RULE
    };
    write_rules(&machine.dir, "rules.json", &lower);
    let waits = machine.waits("waits", Class::Agent, memory(2));
    assert_eq!(machine.granted(), ["runs"]);
    let mut large = machine.job();
    large.asks("large", Class::Agent, memory(9));
    assert_eq!(large.reply(), "refused: Pool 9 of Some(8)");
    runs.does(Say::GiveUp("runs".into()));
    assert_eq!(waits.reply(), "granted");
}

// The files.

#[test]
fn a_ledger_is_made_only_where_there_is_none_and_no_job_runs() {
    let machine = Machine::without_ledger("made", RULE);
    let asked = machine.asks_itself("early", memory(1));
    assert!(matches!(asked, Err(Error::NoLedger(_))), "{asked:?}");
    assert!(!machine.dir.join("state").exists());

    let slice = machine.dir.join("cgroup").join(SLICE);
    let refuses = || {
        let made = machine.host.create();
        assert!(matches!(made, Err(Error::NotEmpty(_))), "{made:?}");
    };
    std::fs::write(slice.join("cgroup.events"), "populated 1\n").unwrap();
    refuses();
    std::fs::remove_file(slice.join("cgroup.events")).unwrap();
    refuses();
    assert!(!machine.dir.join("state/ledger.json").exists());
    // No job has run since the machine started: the slice is not there.
    std::fs::remove_dir(&slice).unwrap();
    machine.host.create().unwrap();
    machine.takes("one", memory(1));
    refuses();
    assert_eq!(machine.granted(), ["one"]);
    for (file, mode) in [
        ("state", 0o700),
        ("state/ledger.json", 0o600),
        ("state/ledger.lock", 0o600),
        ("claims.jsonl", 0o600),
    ] {
        let found = std::fs::metadata(machine.dir.join(file)).unwrap();
        assert_eq!(found.permissions().mode() & 0o777, mode, "{file}");
    }
}

/// A file of version 5 is read for as long as that is the version: a change
/// of its words, in the decision's types too, is a new one.
#[test]
fn the_ledgers_words_are_those_of_its_version() {
    let machine = Machine::new("words", RULE);
    let starter = r#"{"boot_id":"b","pid":7,"started":9}"#;
    let text = format!(
        r#"{{"version":5,"freed":3,"ended_at":6,"windows_ended_at":4,"card_ended_at":5,"memory_given_back_at":2,"card_given_back_at":3,"granted":[{{"claim":"a","class":"user","granted_at":5,"needs":{{"hold":1,"ceiling":2,"windows":3,"card":{{"memory":4}},"all_cores":true}},"starter":{starter},"unit":"host-a.scope","group":{{"boot_id":"b","path":"jobs.slice/host-a.scope","inode":8}}}}],"waiting":[{{"claim":"c","class":"can_wait","asked_at":1,"repeated_at":2,"needs":{{"hold":1,"ceiling":1,"windows":0,"card":"whole","all_cores":false}},"is_change":false,"starter":{starter},"unit":null,"waited_for":[["gpu_busy",false]]}},{{"claim":"a","class":"user","asked_at":1,"repeated_at":2,"needs":{{"hold":2,"ceiling":2,"windows":3,"card":null,"all_cores":true}},"is_change":true,"starter":{starter},"unit":null,"waited_for":[]}}],"ended":[{{"claim":"e","starter":{starter}}}],"unseen_end_at":7,"card_reserved":"whole","card_shared":4,"unwritten":[{{"v":1,"boot_id":"b","claim":"e","at":1,"lost":0,"event":"released","exit":0,"ended_by":"self"}}]}}"#
    );
    std::fs::write(machine.dir.join("state/ledger.json"), &text).unwrap();
    let read = serde_json::to_value(machine.ledger()).unwrap();
    assert_eq!(
        read,
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    );
}

#[test]
fn old_readings_and_silent_ones_wait_in_their_place() {
    let machine = Machine::new("old", RULE);
    let whole_test = machine.host.ages;
    let needs = on_card(1, CardNeed::Memory(GIB));
    let waits = |host: &Admission, name: &str, spoil: &dyn Fn(&mut Readings), reason| {
        let (stop, _) = std::os::unix::net::UnixStream::pair().unwrap();
        let read = |ledger: &Ledger| {
            let mut readings = readings(&machine.dir, ledger);
            spoil(&mut readings);
            readings
        };
        let ask = ask(name, Class::Agent, needs.clone());
        let outcome = host.wait(ask, read, Some(stop.as_fd()));
        assert_eq!(outcome, Ok(Outcome::Stopped), "{name}");
        assert_eq!(machine.waited_for(name), [(reason, false)], "{name}");
    };
    // Each with an age of its own, that the others are far from.
    let old = since_the_start() - 1;
    let host = |ages| Admission {
        ages,
        ..machine.host.clone()
    };
    let wsl = host(Ages {
        wsl: old,
        ..whole_test
    });
    let pool = host(Ages {
        pool: old,
        ..whole_test
    });
    let card = host(Ages {
        card: old,
        ..whole_test
    });
    let windows = host(Ages {
        windows: old,
        ..whole_test
    });
    waits(
        &wsl,
        "wsl",
        &|r| r.wsl_available.as_mut().unwrap().at = 0,
        WaitReason::WslSilent,
    );
    waits(
        &pool,
        "pool",
        &|r| r.pool.as_mut().unwrap().at = 0,
        WaitReason::PoolSilent,
    );
    waits(
        &card,
        "card",
        &|r| r.card.as_mut().unwrap().at = 0,
        WaitReason::GpuSilent,
    );
    waits(
        &windows,
        "windows",
        &|r| r.windows.as_mut().unwrap().at = 0,
        WaitReason::WindowsSilent,
    );
    waits(
        &machine.host,
        "none",
        &|r| r.wsl_available = None,
        WaitReason::WslSilent,
    );
    waits(
        &machine.host,
        "ahead",
        &|r| r.wsl_available.as_mut().unwrap().at += 60 * MINUTE,
        WaitReason::WslSilent,
    );
    machine.takes("fresh", needs.clone());

    // A job whose group did not answer: what it holds is not known.
    machine.takes("runs", memory(1));
    waits(
        &machine.host,
        "beside",
        &|r| {
            let held = &mut r.pool.as_mut().unwrap().value.held;
            held.insert("runs".into(), None);
        },
        WaitReason::PoolSilent,
    );
}

/// The answer does not wait for the record: its line is kept until it can be
/// written.
#[test]
fn a_record_that_cannot_be_written_loses_no_line_and_holds_nobody_up() {
    let machine = Machine::new("record", RULE);
    let record = machine.dir.join("claims.jsonl");
    std::fs::create_dir(&record).unwrap();
    machine.takes("job", memory(4));
    assert_eq!(machine.ledger().unwritten.len(), 2);
    std::fs::remove_dir(&record).unwrap();
    // Another tool's line, cut short by a full disk.
    std::fs::write(&record, r#"{"event":"asked","v":1"#).unwrap();
    machine.host.give_up("job").unwrap();
    assert!(machine.ledger().unwritten.is_empty());
    let text = std::fs::read_to_string(&record).unwrap();
    let whole = text.lines().skip(1);
    let events: Vec<String> = whole
        .map(|line| {
            let line: serde_json::Value = serde_json::from_str(line).unwrap();
            line["event"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(events, ["asked", "granted", "released"]);
}

#[test]
fn a_claim_is_asked_for_once() {
    let machine = Machine::new("once", RULE);
    machine.takes("job", memory(4));
    let again = machine.asks_itself("job", memory(4));
    assert!(matches!(again, Err(Error::Claim(_))), "{again:?}");
    let endless = Needs {
        card: Some(CardNeed::Memory(u64::MAX)),
        ..memory(1)
    };
    let endless = machine.asks_itself("endless", endless);
    assert!(matches!(endless, Err(Error::Claim(_))), "{endless:?}");
    assert_eq!(machine.granted(), ["job"]);
}

// A process followed system call by system call.

/// Has a new process do what `say` says, and kills it before its `step`th
/// system call: the number of that call, if it got that far.
fn kills(machine: &Machine, say: &Say, step: usize) -> Option<i64> {
    let mut child = machine
        .command("rules.json")
        .env(processes::TRACED, "1")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{}", serde_json::to_string(say).unwrap()).unwrap();
    // It ends once it has done that. Nothing it asks for has to wait.
    drop(stdin);
    let mut steps = 0;
    let mut call_killed_at = None;
    let pid = child.id() as i32;
    follow(&child, |_, call| {
        if steps == step {
            // SAFETY: it has not been waited for yet, so the pid is its own.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            call_killed_at = Some(call);
        }
        steps += 1;
        ControlFlow::Continue(())
    });
    // `follow` has seen it end already.
    let _ = child.wait();
    call_killed_at
}

/// Runs a job from its asking to its release and kills the process before
/// its `step`th system call. Whether it got that far, and whether the record
/// had a line of it twice; what is left is checked.
fn killed_at(step: usize) -> Option<Left> {
    let machine = Machine::new("kill", RULE);
    let run = Say::Run("job".into(), memory(16), None);
    let call_killed_at = kills(&machine, &run, step);
    let at = format!("killed before call {step} ({call_killed_at:?})");
    let ledger = machine
        .host
        .show()
        .unwrap_or_else(|error| panic!("{at}: {error}"));
    let ledger = ledger.ledger;
    let is_known = |ledger: &Ledger| {
        let granted = ledger.granted.iter().any(|grant| grant.claim == "job");
        granted || !ledger.ended.is_empty() || !ledger.unwritten.is_empty()
    };
    let was_known = is_known(&ledger) || !machine.record().is_empty();
    let had_unwritten = !ledger.unwritten.is_empty();
    // Its room is taken until its group is gone.
    if ledger.granted.iter().any(|grant| grant.group.is_some())
        && machine.dir.join("cgroup").join(group_path("job")).exists()
    {
        machine.passes();
        assert_eq!(machine.granted(), ["job"], "{at}");
    }
    remove_group(&machine.dir, "job");
    // Two that write, whatever there was to end.
    machine.host.reserve_card(Some(CardNeed::Whole)).unwrap();
    machine.host.reserve_card(None).unwrap();
    assert!(!is_known(&machine.ledger()), "{at}");
    let mut files: Vec<_> = std::fs::read_dir(machine.dir.join("state"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    files.sort();
    assert_eq!(files, ["ledger.json", "ledger.lock"], "{at}");

    let mut events: Vec<String> = Vec::new();
    let mut was_told_twice = false;
    for line in machine.record() {
        let line = serde_json::to_value(line).unwrap();
        let event = line["event"].as_str().unwrap().to_owned();
        match events.contains(&event) {
            true => was_told_twice = true,
            false => events.push(event),
        }
    }
    let expected: &[&str] = match was_known {
        true => &["asked", "granted", "released"],
        false => &[],
    };
    assert_eq!(events, expected, "{at}");
    machine.takes("next", memory(16));
    call_killed_at.map(|_| Left {
        was_known,
        had_unwritten,
        was_told_twice,
    })
}

struct Left {
    was_known: bool,
    had_unwritten: bool,
    was_told_twice: bool,
}

/// What `killed_at` came to at each step there is.
fn at_every_step<T: Send>(killed_at: impl Fn(usize) -> Option<T> + Sync) -> Vec<T> {
    const THREADS: usize = 8;
    let killed_at = &killed_at;
    std::thread::scope(|all| {
        let threads: Vec<_> = (0..THREADS)
            .map(|first| {
                all.spawn(move || {
                    let steps = (first..).step_by(THREADS);
                    steps.map_while(killed_at).collect::<Vec<T>>()
                })
            })
            .collect();
        let left = threads.into_iter().map(|thread| thread.join().unwrap());
        left.flatten().collect()
    })
}

#[test]
fn killed_at_any_step_a_job_leaves_a_whole_ledger_and_loses_no_line() {
    let left = at_every_step(killed_at);
    let count = |is: fn(&Left) -> bool| left.iter().filter(|left| is(left)).count();
    // Before the first write, between ledger and record, and between the
    // record and the ledger that says it is there: each was met.
    assert!(count(|left| !left.was_known) > 0);
    assert!(count(|left| left.had_unwritten) > 0);
    assert!(count(|left| left.was_told_twice) > 0);
    eprintln!("killed at {} steps", left.len());
}

const SETTINGS: &str = "what the settings say";

/// Whether the state folder has the settings, whole, and whether a ledger
/// that can be read.
fn in_charge(machine: &Machine, at: &str) -> (bool, bool) {
    let settings = std::fs::read_to_string(machine.dir.join("state/settings.toml"));
    if let Ok(settings) = &settings {
        assert_eq!(settings, SETTINGS, "{at}");
    }
    let has_ledger = match machine.host.show() {
        Ok(_) => true,
        Err(Error::NoLedger(_)) => false,
        Err(error) => panic!("{at}: {error}"),
    };
    (settings.is_ok(), has_ledger)
}

/// Whoever else gives out this room looks for the settings alone.
#[test]
fn killed_at_any_step_host_is_in_charge_only_from_its_settings_on() {
    let left = at_every_step(|step| {
        let machine = Machine::without_ledger("kill-open", RULE);
        let call = kills(&machine, &Say::Open, step);
        let at = format!("opening, killed before call {step} ({call:?})");
        let left = in_charge(&machine, &at);
        assert_ne!(left, (true, false), "{at}");
        match machine.host.open(SETTINGS) {
            Err(Error::NotEmpty(_)) if left.0 => {}
            again => assert_eq!(again, Ok(()), "{at}"),
        }
        assert_eq!(in_charge(&machine, &at), (true, true), "{at}");
        machine.takes("job", memory(4));
        call.map(|_| left)
    });
    assert!(left.contains(&(false, true)), "the ledger was there first");

    let left = at_every_step(|step| {
        let machine = Machine::without_ledger("kill-close", RULE);
        machine.host.open(SETTINGS).unwrap();
        let call = kills(&machine, &Say::Close, step);
        let at = format!("closing, killed before call {step} ({call:?})");
        let left = in_charge(&machine, &at);
        assert_ne!(left, (false, true), "{at}");
        machine
            .host
            .close()
            .unwrap_or_else(|error| panic!("{at}: {error}"));
        assert_eq!(in_charge(&machine, &at), (false, false), "{at}");
        let mut names: Vec<String> = std::fs::read_dir(machine.dir.join("state"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .map(|name| name.split('-').next().unwrap().to_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["ledger.closed", "ledger.lock", "settings.closed"],
            "{at}"
        );
        call.map(|_| left)
    });
    assert!(
        left.contains(&(true, false)),
        "the settings were there last"
    );
}

#[test]
fn host_is_not_put_in_charge_beside_jobs_its_ledger_does_not_know() {
    let machine = Machine::without_ledger("open-populated", RULE);
    let slice = machine.dir.join("cgroup").join(SLICE);
    let populated = |is: u8| {
        let events = format!("populated {is}\nfrozen 0\n");
        std::fs::write(slice.join("cgroup.events"), events).unwrap();
    };
    for has_ledger in [false, true] {
        populated(1);
        let refused = machine.host.open(SETTINGS);
        assert!(matches!(refused, Err(Error::NotEmpty(_))), "{refused:?}");
        assert_eq!(in_charge(&machine, "refused"), (false, has_ledger));
        populated(0);
        if !has_ledger {
            machine.host.create().unwrap();
        }
    }
    assert_eq!(machine.host.open(SETTINGS), Ok(()));
}

#[test]
fn nothing_that_waits_or_is_still_to_be_told_is_lost_when_host_is_closed() {
    let machine = Machine::without_ledger("close-in-use", RULE);
    machine.host.open(SETTINGS).unwrap();
    let refused = |why: &str| {
        match machine.host.close() {
            Err(Error::InUse(told)) => assert!(told.starts_with(why), "{told}"),
            other => panic!("{why}: {other:?}"),
        }
        assert_eq!(in_charge(&machine, why), (true, true));
    };
    machine.host.reserve_card(Some(CardNeed::Whole)).unwrap();
    let mut waits = machine.waits("waits", Class::Agent, on_card(1, CardNeed::Whole));
    refused("1 request waits");
    machine.host.reserve_card(None).unwrap();
    assert_eq!(waits.reply(), "granted");

    let path = make_group(&machine.dir, "waits");
    waits.does(Say::Confirm("waits".into(), path));
    remove_group(&machine.dir, "waits");
    refused("1 job has ended and is not in the record yet");
    waits.does(Say::Release("waits".into(), Some(0)));

    let record = machine.dir.join("claims.jsonl");
    std::fs::remove_file(&record).unwrap();
    std::fs::create_dir(&record).unwrap();
    machine.takes("job", memory(4));
    machine.host.give_up("job").unwrap();
    refused("3 lines are not in the record yet");
    std::fs::remove_dir(&record).unwrap();
    assert_eq!(machine.host.close().map(|aside| aside.len()), Ok(2));
    assert_eq!(machine.record().len(), 3);
}

/// The last one is why it waits now, however often it was told before.
#[test]
fn a_reason_that_comes_again_is_the_last_in_the_ledger_and_once_in_the_record() {
    let machine = Machine::new("reason-again", RULE);
    let last = || {
        machine.ledger().waiting[0]
            .waited_for
            .last()
            .map(|why| why.0)
    };
    machine.host.reserve_card(Some(CardNeed::Whole)).unwrap();
    let _waits = machine.waits("waits", Class::Agent, on_card(16, CardNeed::Whole));
    assert_eq!(last(), Some(WaitReason::GpuReservation));
    machine.takes("fills", memory(4));
    machine.host.reserve_card(None).unwrap();
    until("the pool to be why", || last() == Some(WaitReason::Pool));
    machine.host.reserve_card(Some(CardNeed::Whole)).unwrap();
    machine.host.give_up("fills").unwrap();
    until("the card to be why again", || {
        last() == Some(WaitReason::GpuReservation)
    });
    machine.passes();
    let told = machine.waited_for("waits");
    let of_card = told
        .iter()
        .filter(|why| why.0 == WaitReason::GpuReservation);
    assert_eq!(of_card.count(), 1, "{told:?}");
}

#[test]
fn ctrl_z_waits_until_the_lock_is_let_go() {
    let machine = Machine::new("ctrl-z", RULE);
    let mut command = machine.command("rules.json");
    command.env(processes::TRACED, "1");
    let mut job = Job::of(command.spawn().unwrap());
    job.asks("job", Class::Agent, memory(4));
    let pid = job.pid();
    let mut was_sent = false;
    follow(&job.child, |_, call| match call == libc::SYS_fsync {
        // It writes the ledger, so it has the lock.
        true => {
            // SAFETY: the pid is of a child that runs.
            unsafe { libc::kill(pid, libc::SIGTSTP) };
            was_sent = true;
            ControlFlow::Break(())
        }
        false => ControlFlow::Continue(()),
    });
    assert!(was_sent);
    job.until_stopped();
    let (tell, told) = channel();
    let host = machine.host.clone();
    std::thread::spawn(move || tell.send(host.reserve_card(Some(CardNeed::Whole))));
    let most = ahjo_testkit::timeout(Duration::from_secs(10));
    let passed = told.recv_timeout(most).expect("the lock is free");
    assert_eq!(passed, Ok(()));
    assert_eq!(machine.granted(), ["job"], "what it began is whole");
    job.signal(libc::SIGCONT);
    assert_eq!(job.reply(), "granted");
}

// Readings of an earlier ledger, and what goes wrong while it waits.

/// This process's own request, with readings a test changes: `reads` is
/// given which reading it is, the ledger, and the machine's own.
fn asks_reading(
    machine: &Machine,
    claim: &str,
    needs: Needs,
    mut reads: impl FnMut(usize, &Ledger, Readings) -> Readings,
) -> Result<Outcome, Error> {
    let mut count = 0;
    let read = |ledger: &Ledger| {
        count += 1;
        reads(count, ledger, readings(&machine.dir, ledger))
    };
    machine
        .host
        .wait(ask(claim, Class::Agent, needs), read, None)
}

/// A machine on which every request is at the front as it asks.
fn all_at_the_front(label: &str) -> Machine {
    let rules = Rules {
        pool: 23 * GIB,
        front_after_ms: 0,
        ..RULE
    };
    Machine::new(label, rules)
}

/// A job of this process with a group.
fn runs(machine: &Machine, claim: &str, needs: Needs) {
    machine.takes(claim, needs);
    let path = make_group(&machine.dir, claim);
    machine.host.confirm(claim, &path).unwrap();
}

fn with_wsl(mut readings: Readings, claim: &str, held: u64, available: u64) -> Readings {
    readings.wsl_available.as_mut().unwrap().value = available * GIB;
    let pool = &mut readings.pool.as_mut().unwrap().value;
    if let Some(known) = pool.held.get_mut(claim) {
        *known = Some(held * GIB);
    }
    readings
}

/// WSL had 14 GiB free beside a job of 14; that ends before the look.
#[test]
fn a_job_that_ends_after_the_reading_does_not_have_a_request_refused() {
    let machine = all_at_the_front("ends");
    runs(&machine, "ends", memory(14));
    let outcome = asks_reading(&machine, "large", memory(10), |n, _, read| match n {
        1 => {
            let read = with_wsl(read, "ends", 14, 14);
            remove_group(&machine.dir, "ends");
            read
        }
        _ => with_wsl(read, "ends", 0, 28),
    });
    assert_eq!(outcome, Ok(Outcome::Granted));
    assert_eq!(machine.waited_for("large"), [], "it is no reason to tell");
}

/// WSL has 14 GiB free beside a job of 14, and nothing says what that holds.
#[test]
fn a_silent_pool_does_not_have_a_request_at_the_front_refused() {
    let machine = all_at_the_front("silent-pool");
    runs(&machine, "runs", memory(14));
    let (stop, _) = std::os::unix::net::UnixStream::pair().unwrap();
    let read = |ledger: &Ledger| {
        let mut read = with_wsl(readings(&machine.dir, ledger), "runs", 14, 14);
        read.pool = None;
        read
    };
    let large = ask("large", Class::Agent, memory(10));
    let outcome = machine.host.wait(large, read, Some(stop.as_fd()));
    assert_eq!(outcome, Ok(Outcome::Stopped));
    let told = machine.waited_for("large");
    assert_eq!(told, [(WaitReason::PoolSilent, false)]);
}

/// Its memory was free no more when WSL was read, and its group was not yet
/// in the ledger when the pool was.
#[test]
fn a_job_that_begins_after_the_reading_does_not_have_a_request_refused() {
    let machine = all_at_the_front("begins");
    machine.takes("begins", memory(14));
    let mut looks = 0;
    let outcome = asks_reading(&machine, "large", memory(10), |n, _, read| {
        looks = n;
        let read = with_wsl(read, "begins", 14, 14);
        match n {
            1 => {
                let path = make_group(&machine.dir, "begins");
                machine.host.confirm("begins", &path).unwrap();
            }
            2 => {}
            _ => return with_wsl(read, "begins", 0, 28),
        }
        if n == 2 {
            // The look by this one says to wait; then room comes free.
            let host = machine.host.clone();
            let dir = machine.dir.clone();
            std::thread::spawn(move || {
                until("it to wait", || {
                    let ledger = host.show().unwrap().ledger;
                    ledger.waiting.iter().any(|w| !w.waited_for.is_empty())
                });
                remove_group(&dir, "begins");
                host.reserve_card(None).unwrap();
            });
        }
        read
    });
    assert_eq!(outcome, Ok(Outcome::Granted));
    assert!(looks >= 3, "{looks}");
    assert_eq!(machine.waited_for("large"), [(WaitReason::Pool, false)]);
}

/// The first of the jobs on the card sets what they share.
#[test]
fn a_card_job_that_ends_after_the_reading_does_not_lower_what_others_share() {
    let machine = all_at_the_front("shared");
    runs(&machine, "ends", on_card(1, CardNeed::Memory(12 * GIB)));
    let needs = on_card(1, CardNeed::Memory(GIB));
    let outcome = asks_reading(&machine, "next", needs, |n, _, mut read| {
        if n == 1 {
            read.card.as_mut().unwrap().value.free = 2 * GIB;
            remove_group(&machine.dir, "ends");
        }
        read
    });
    assert_eq!(outcome, Ok(Outcome::Granted));
    assert_eq!(machine.ledger().card_shared, 14 * GIB - GIB / 2);
}

/// What Windows had free was read while a job there still had its memory.
#[test]
fn a_windows_job_that_ends_after_the_reading_is_no_reason_to_tell() {
    let machine = Machine::new("windows-ends", RULE);
    let windows = Needs {
        windows: 8 * GIB,
        ..memory(1)
    };
    runs(&machine, "ends", windows.clone());
    let outcome = asks_reading(&machine, "next", windows, |n, _, mut read| {
        if n == 1 {
            read.windows.as_mut().unwrap().value = Windows::Memory {
                total: 64 * GIB,
                available: 5 * GIB,
            };
            remove_group(&machine.dir, "ends");
        }
        read
    });
    assert_eq!(outcome, Ok(Outcome::Granted));
    assert_eq!(machine.waited_for("next"), []);
    assert!(machine.ledger().windows_ended_at > 0);
}

/// By the first reading the one at the front would not fit alone, and then
/// no room is kept for it.
#[test]
fn a_job_that_ends_after_the_reading_does_not_cost_the_front_its_place() {
    let machine = all_at_the_front("place");
    runs(&machine, "ends", memory(14));
    let front = machine.waits("front", Class::Agent, memory(10));
    let mut looks = 0;
    let outcome = asks_reading(&machine, "small", memory(2), |n, _, read| {
        looks = n;
        match n {
            1 => {
                let read = with_wsl(read, "ends", 14, 12);
                remove_group(&machine.dir, "ends");
                read
            }
            _ => read,
        }
    });
    assert_eq!(outcome, Ok(Outcome::Granted));
    assert!(looks > 1, "it looked again before it passed the front");
    assert_eq!(front.reply(), "granted");
}

/// Something ends between every reading and its look.
#[test]
fn a_stream_of_ends_neither_refuses_nor_spins_and_what_is_free_is_given() {
    let machine = all_at_the_front("stream");
    for n in 1..=7 {
        runs(&machine, &format!("ends{n}"), memory(1));
    }
    let mut read_at = Vec::new();
    let mut small = None;
    let outcome = asks_reading(&machine, "large", memory(10), |n, _, read| {
        read_at.push(Instant::now());
        if n > 7 {
            return read;
        }
        let read = with_wsl(read, "", 0, 14);
        remove_group(&machine.dir, &format!("ends{n}"));
        if n == 7 {
            // Free by any reading: no pause, and no second look.
            let needs = Needs {
                hold: GIB / 2,
                ..memory(1)
            };
            let mut looks = 0;
            let asked = Ask {
                class: Class::User,
                ..ask("small", Class::User, needs)
            };
            let stale = |ledger: &Ledger| {
                looks += 1;
                let mut read = readings(&machine.dir, ledger);
                read.wsl_available.as_mut().unwrap().at = ledger.ended_at;
                read
            };
            small = Some((machine.host.wait(asked, stale, None), looks));
        }
        read
    });
    assert_eq!(outcome, Ok(Outcome::Granted));
    assert_eq!(small, Some((Ok(Outcome::Granted), 1)));
    // At once, and then after 10, 20, 40, 80 and 160 ms.
    assert!(read_at[6] - read_at[5] >= Duration::from_millis(160));
}

#[test]
fn a_request_above_the_machine_is_refused_by_any_readings() {
    let machine = all_at_the_front("above-old");
    runs(&machine, "ends", memory(1));
    let freed = machine.ledger().freed;
    let mut looks = 0;
    let outcome = asks_reading(&machine, "huge", memory(24), |n, _, mut read| {
        looks = n;
        read.wsl_available.as_mut().unwrap().at = 0;
        read
    });
    assert!(matches!(outcome, Ok(Outcome::Refused(..))), "{outcome:?}");
    assert_eq!(looks, 1);
    let [ClaimEvent::Refused { why, .. }] = machine.events("huge")[..] else {
        panic!("{:?}", machine.events("huge"));
    };
    assert_eq!(why, Refusal::AboveMachineLimit);
    assert_eq!(machine.ledger().freed, freed, "nobody waited behind it");
}

/// Nobody sets the clock the ledger's times are on; the record has the time
/// of day.
#[test]
fn the_ledgers_times_do_not_follow_the_time_of_day() {
    let machine = Machine::new("clock", RULE);
    let (from, from_unix) = (clock_ms(), unix_ms());
    machine.takes("runs", memory(12));
    let _waits = machine.waits("waits", Class::Agent, memory(10));
    machine.takes("ends", on_card(1, CardNeed::Memory(GIB)));
    machine.host.give_up("ends").unwrap();
    let ledger = machine.ledger();
    let waiting = &ledger.waiting[0];
    for at in [
        ledger.granted[0].granted_at,
        waiting.asked_at,
        waiting.repeated_at,
        ledger.ended_at,
        ledger.card_ended_at,
    ] {
        assert!((from..=clock_ms()).contains(&at), "{at}");
    }
    // As the kernel tells it to everyone.
    let uptime = std::fs::read_to_string("/proc/uptime").unwrap();
    let uptime: f64 = uptime.split(' ').next().unwrap().parse().unwrap();
    assert!(from as f64 <= uptime * 1000. + 10., "{from} {uptime}");
    for line in machine.record() {
        assert!(line.at + 1000 > from_unix && line.at < unix_ms() + 1000);
    }
}

static TOLD_IN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static WAS_FREE: std::sync::Mutex<Vec<bool>> = std::sync::Mutex::new(Vec::new());

#[test]
fn what_could_not_be_written_is_told_with_the_lock_let_go() {
    let mut machine = Machine::new("tell", RULE);
    TOLD_IN.set(machine.dir.join("state/ledger.lock")).unwrap();
    machine.host.tell = |_| {
        let lock = std::fs::File::open(TOLD_IN.get().unwrap()).unwrap();
        WAS_FREE.lock().unwrap().push(lock.try_lock().is_ok());
    };
    std::fs::create_dir(machine.dir.join("claims.jsonl")).unwrap();
    machine.takes("job", memory(1));
    assert_eq!(*WAS_FREE.lock().unwrap(), [true]);
}

/// A folder of this name cannot be removed as a leftover, so no write gets
/// further.
fn no_write(machine: &Machine) -> PathBuf {
    let folder = machine.dir.join("state/.ahjo-save-0-0");
    std::fs::create_dir(&folder).unwrap();
    folder
}

#[test]
fn a_repeat_that_cannot_be_written_does_not_end_the_waiting() {
    let rules = Rules {
        look_ms: 10,
        repeat_ms: 10,
        ..RULE
    };
    let machine = Machine::new("full", rules);
    machine.takes("all", memory(16));
    let waits = machine.waits("waits", Class::Agent, memory(4));
    let reads = || {
        std::fs::read(machine.dir.join("reads-waits"))
            .unwrap()
            .len()
    };
    let full = no_write(&machine);
    let before = reads();
    until("some looks that write nothing", || reads() > before + 5);
    assert!(waits.has_no_reply());
    std::fs::remove_dir(full).unwrap();
    let repeated_at = machine.ledger().waiting[0].repeated_at;
    until("a repeat", || {
        machine.ledger().waiting[0].repeated_at > repeated_at
    });
    machine.host.give_up("all").unwrap();
    assert_eq!(waits.reply(), "granted");
}

/// One read of the ledger gets something else: a pipe is in its place, and
/// whoever opens that waits until the file is back.
#[test]
fn a_request_that_fails_is_taken_back() {
    let machine = Machine::new("fails", RULE);
    machine.takes("all", memory(16));
    let file = machine.dir.join("state/ledger.json");
    let aside = machine.dir.join("aside.json");
    let waits = machine.waits("waits", Class::Agent, memory(4));
    std::fs::hard_link(&file, &aside).unwrap();
    let pipe = machine.dir.join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    // In one step, whatever it reads just then; and this wakes it.
    std::fs::rename(&pipe, &file).unwrap();
    // Opens once it reads.
    let mut write = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();
    write.write_all(b"no ledger").unwrap();
    drop(write);
    let reply = waits.reply();
    assert!(
        reply.starts_with("error: Host's ledger is broken"),
        "{reply}"
    );
    let ledger = machine.ledger();
    assert!(ledger.waiting.is_empty(), "{ledger:?}");
    assert_eq!(ledger.granted.len(), 1);
}

/// The id is taken: the request that has it keeps its place.
#[test]
fn a_request_with_anothers_id_takes_nothing_back() {
    let machine = Machine::new("anothers", RULE);
    machine.takes("all", memory(16));
    let waits = machine.waits("same", Class::Agent, memory(4));
    let again = machine.asks_itself("same", memory(4));
    assert!(matches!(again, Err(Error::Claim(_))), "{again:?}");
    machine.host.give_up("all").unwrap();
    assert_eq!(waits.reply(), "granted");
}

// Other room for a job that has some.

/// A job that holds `hold` and may touch all of the pool.
fn room_to_grow(hold: u64) -> Needs {
    Needs {
        ceiling: 16 * GIB,
        ..memory(hold)
    }
}

#[test]
fn less_room_is_given_back_at_once_and_wakes_who_waits() {
    let machine = Machine::new("less", RULE);
    runs(&machine, "service", room_to_grow(12));
    let waits = machine.waits("waits", Class::Agent, memory(10));
    let read = |_: &Ledger| -> Readings { panic!("nothing is read to give room back") };
    let less = change("service", Some(6), None);
    let outcome = machine.host.change_room(less, false, read, None);
    assert_eq!(outcome, Ok(Outcome::Granted));
    assert_eq!(waits.reply(), "granted");
    assert_eq!(machine.has("service"), (6, None));
    // To what it has, it is no change.
    assert_eq!(machine.changes("service", Some(6), None), "granted");
    assert_eq!(machine.changed("service"), [(12, 6)]);
}

#[test]
fn more_room_is_given_when_there_is_and_not_yet_changes_nothing() {
    let machine = Machine::new("more", RULE);
    runs(&machine, "service", room_to_grow(6));
    runs(&machine, "other", memory(6));
    assert_eq!(machine.changes("service", Some(10), None), "granted");
    let before = machine.ledger();
    assert_eq!(
        machine.changes("service", Some(11), None),
        "not yet: it needs 1 GiB more of the memory for jobs, which has 0 GiB free"
    );
    assert_eq!(machine.ledger(), before);
    let mut waits = machine.waits_to_change("service", Some(14), None);
    assert_eq!(machine.has("service"), (10, None), "it keeps what it had");
    remove_group(&machine.dir, "other");
    machine.passes();
    assert_eq!(waits.reply(), "granted");
    assert_eq!(machine.has("service"), (14, None));
    assert_eq!(machine.changed("service"), [(6, 10), (10, 14)]);
    // The claim was answered once, and no change says otherwise.
    assert_eq!(machine.waited_for("service"), []);

    // Told to stop, it takes the change back and nothing else.
    runs(&machine, "small", memory(1));
    waits.say(&Say::Change("service".into(), Some(16), None, true));
    machine.until_waiting("service");
    waits.say(&Say::Stop);
    assert_eq!(waits.reply(), "stopped");
    assert!(machine.ledger().waiting.is_empty());
    assert_eq!(machine.has("service"), (14, None));
}

/// 8 and 8 of 16, and both ask for 10.
#[test]
fn of_two_jobs_that_would_wait_for_each_other_the_second_is_refused() {
    let machine = Machine::new("each-other", RULE);
    runs(&machine, "first", room_to_grow(8));
    runs(&machine, "second", room_to_grow(8));
    let waits = machine.waits_to_change("first", Some(10), None);
    let mut second = machine.job();
    second.say(&Say::Change("second".into(), Some(10), None, true));
    assert_eq!(second.reply(), "refused: Pool 2 of Some(0)");
    assert_eq!(machine.has("second"), (8, None));
    assert!(waits.has_no_reply());
    remove_group(&machine.dir, "second");
    machine.passes();
    assert_eq!(waits.reply(), "granted");
}

/// A request for the whole pool has room kept for it while all jobs may end.
#[test]
fn a_job_that_begins_to_wait_for_more_opens_the_room_kept_on_its_end() {
    // Nobody looks again of themselves.
    let rules = Rules {
        front_after_ms: since_the_start(),
        ..RULE
    };
    let machine = Machine::new("change-opens", rules);
    runs(&machine, "service", room_to_grow(4));
    runs(&machine, "other", memory(6));
    let whole = machine.waits("whole", Class::Agent, memory(16));
    machine.comes_to_the_front("whole");
    let small = machine.waits("small", Class::Agent, memory(2));
    assert_eq!(machine.waited_for("small"), [(WaitReason::Pool, true)]);
    let _waits = machine.waits_to_change("service", Some(12), None);
    assert_eq!(small.reply(), "granted");
    assert!(whole.has_no_reply());
}

/// Asks for `needs` by readings the test makes up, the first of them taken
/// just before "service" makes the change `less`. It is not to wait.
fn asks_as_room_is_given_back(
    machine: &Machine,
    less: (Option<u64>, Option<u64>),
    needs: Needs,
    mut readings: impl FnMut(&Ledger, bool) -> Readings,
) -> Outcome {
    let mut is_first = true;
    let read = |ledger: &Ledger| {
        let read = readings(ledger, is_first);
        if std::mem::take(&mut is_first) {
            assert_eq!(machine.changes("service", less.0, less.1), "granted");
        }
        read
    };
    let (stop, other) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(other);
    let ask = ask("new", Class::Agent, needs);
    machine.host.wait(ask, read, Some(stop.as_fd())).unwrap()
}

/// Of its 10 it holds 2 when that is read, and all 10 once it has said 2.
#[test]
fn memory_read_before_a_change_gave_some_back_is_not_given() {
    let machine = Machine::new("change-stale", RULE);
    runs(&machine, "service", room_to_grow(10));
    let read = |ledger: &Ledger, is_first: bool| {
        let (held, free) = if is_first { (2, 24) } else { (10, 16) };
        with_wsl(readings(&machine.dir, ledger), "service", held, free)
    };
    let less = (Some(2), None);
    let outcome = asks_as_room_is_given_back(&machine, less, memory(14), read);
    assert_eq!(outcome, Outcome::Stopped);
    // What it lets go of is given.
    let read = |ledger: &Ledger| readings(&machine.dir, ledger);
    let again = ask("again", Class::Agent, memory(14));
    let outcome = machine.host.wait(again, read, None);
    assert_eq!(outcome, Ok(Outcome::Granted));
}

/// Of 14 it has loaded nothing when that is read, and all its 10 once it has
/// said 1.
#[test]
fn card_memory_read_before_a_change_gave_some_back_is_not_given() {
    let machine = Machine::new("change-stale-card", RULE);
    let card = |gib| on_card(1, CardNeed::Memory(gib * GIB));
    runs(&machine, "service", card(10));
    let read = |ledger: &Ledger, is_first: bool| {
        let mut read = readings(&machine.dir, ledger);
        if !is_first {
            read.card.as_mut().unwrap().value.free = 4 * GIB;
        }
        read
    };
    let less = (None, Some(1));
    let outcome = asks_as_room_is_given_back(&machine, less, card(12), read);
    assert_eq!(outcome, Outcome::Stopped);
    let read = |ledger: &Ledger| readings(&machine.dir, ledger);
    let again = ask("again", Class::Agent, card(12));
    let outcome = machine.host.wait(again, read, None);
    assert_eq!(outcome, Ok(Outcome::Granted));
}

/// The clock is far behind the first's time, as within one millisecond it
/// can be no later: the second is the later one all the same.
#[test]
fn of_two_changes_the_one_asked_last_is_the_later() {
    let machine = Machine::new("change-same-time", RULE);
    runs(&machine, "a", room_to_grow(8));
    runs(&machine, "b", room_to_grow(8));
    let first = machine.waits_to_change("b", Some(10), None);
    let asked_at = clock_ms() + 60 * MINUTE;
    machine.edit(|ledger| ledger.waiting[0].asked_at = asked_at);
    let read = |ledger: &Ledger| readings(&machine.dir, ledger);
    let second = change("a", Some(10), None);
    let outcome = machine.host.change_room(second, true, read, None).unwrap();
    assert!(
        matches!(outcome, Outcome::Refused(_, Refused::WaitsForEachOther)),
        "{outcome:?}"
    );
    assert!(first.has_no_reply());
}

/// More memory and less of the card needs no word from the card.
#[test]
fn a_card_that_fails_refuses_no_change_for_less_of_it() {
    let machine = Machine::new("change-card-fails", RULE);
    runs(&machine, "service", on_card(2, CardNeed::Memory(8 * GIB)));
    machine.edit(|ledger| ledger.granted[0].needs.ceiling = 16 * GIB);
    runs(&machine, "other", memory(14));
    let mut looks = 0;
    let read = |ledger: &Ledger| {
        looks += 1;
        if looks == 2 {
            remove_group(&machine.dir, "other");
        }
        let mut read = readings(&machine.dir, ledger);
        read.card = None;
        read.card_fails = Some("NVML: lost".into());
        read
    };
    // It looks again of itself.
    let mut host = machine.host.clone();
    host.look_every = Duration::from_millis(10);
    let outcome = host.change_room(change("service", Some(6), Some(4)), true, read, None);
    assert_eq!(outcome, Ok(Outcome::Granted));
    let part = Some(CardNeed::Memory(4));
    assert_eq!(machine.has("service"), (6, part));
}

#[test]
fn a_killed_asker_takes_its_change_with_it_and_not_the_claim() {
    let machine = Machine::new("change-asker", RULE);
    runs(&machine, "service", room_to_grow(8));
    runs(&machine, "other", memory(8));
    let mut waits = machine.waits_to_change("service", Some(12), None);
    waits.dies();
    machine.passes();
    assert!(machine.ledger().waiting.is_empty());
    assert_eq!(machine.has("service"), (8, None));
    assert_eq!(machine.changes("service", Some(4), None), "granted");
}

#[test]
fn one_change_is_made_at_a_time() {
    let machine = Machine::new("change-twice", RULE);
    runs(&machine, "service", room_to_grow(8));
    runs(&machine, "other", memory(8));
    let waits = machine.waits_to_change("service", Some(12), None);
    let before = machine.ledger();
    let read = |ledger: &Ledger| readings(&machine.dir, ledger);
    for hold in [4, 14] {
        let again = change("service", Some(hold), None);
        let again = machine.host.change_room(again, true, read, None);
        assert!(matches!(again, Err(Error::NotToHave(_))), "{again:?}");
    }
    assert_eq!(machine.ledger(), before);
    assert!(waits.has_no_reply());
    let above = change("other", Some(9), None);
    let above = machine.host.change_room(above, false, read, None);
    assert!(matches!(above, Err(Error::NotToHave(_))), "{above:?}");
    let nobody = change("nobody", Some(1), None);
    let nobody = machine.host.change_room(nobody, false, read, None);
    assert!(matches!(nobody, Err(Error::Claim(_))), "{nobody:?}");
}

/// Its starter does as it would without one, and the job's end is the end of
/// the change too.
#[test]
fn a_waiting_change_is_nothing_to_its_starter() {
    let machine = Machine::new("change-starter", RULE);
    runs(&machine, "service", room_to_grow(8));
    runs(&machine, "other", memory(8));
    let waits = machine.waits_to_change("service", Some(12), None);
    let host = &machine.host;
    host.confirm("service", &group_path("service")).unwrap();
    let early = host.release("service", Some(0), None).unwrap_err();
    assert!(early.to_string().contains("still runs"), "{early}");
    let given_up = host.give_up("service");
    assert!(matches!(given_up, Err(Error::Claim(_))), "{given_up:?}");
    assert_eq!(machine.ledger().waiting.len(), 1);
    assert!(waits.has_no_reply());

    remove_group(&machine.dir, "service");
    host.release("service", Some(0), None).unwrap();
    let ledger = machine.ledger();
    assert!(ledger.waiting.is_empty() && ledger.ended.is_empty());
    let itself = (Some(0), Some(EndedBy::Itself));
    assert_eq!(machine.released("service"), [itself]);
    assert_eq!(waits.reply(), "error: The claim service does not wait");
}

#[test]
fn a_job_gives_the_card_back_and_asks_for_it_again() {
    let machine = Machine::new("change-card", RULE);
    let part = |gib| Some(CardNeed::Memory(gib));
    runs(&machine, "service", on_card(2, CardNeed::Memory(10 * GIB)));
    let render = on_card(2, CardNeed::Memory(8 * GIB));
    let waits = machine.waits("render", Class::Agent, render);
    assert_eq!(machine.changes("service", None, Some(5)), "granted");
    assert_eq!(waits.reply(), "granted");
    assert_eq!(machine.has("service"), (2, part(5)));
    assert_eq!(
        machine.changes("service", None, Some(9)),
        "not yet: it needs 4 GiB more of the graphics card, which has 0.5 GiB for it"
    );
    assert_eq!(machine.changes("service", None, Some(0)), "granted");
    assert_eq!(machine.has("service"), (2, None));
    assert_eq!(machine.changes("service", Some(1), Some(5)), "granted");
    assert_eq!(machine.has("service"), (1, part(5)));
    assert_eq!(machine.changed("service"), [(2, 2), (2, 2), (2, 1)]);
}

/// WSL had 14 GiB free beside a job of 14; that ends before the look. One
/// that does not wait looks again all the same: that was no answer.
#[test]
fn a_change_asked_as_another_job_ends_gets_its_room() {
    for waits in [false, true] {
        let machine = all_at_the_front(&format!("change-ends-{waits}"));
        runs(&machine, "service", room_to_grow(2));
        runs(&machine, "ends", memory(14));
        let mut count = 0;
        let read = |ledger: &Ledger| {
            count += 1;
            let read = readings(&machine.dir, ledger);
            if count > 1 {
                return with_wsl(read, "ends", 0, 28);
            }
            let read = with_wsl(read, "ends", 14, 14);
            remove_group(&machine.dir, "ends");
            read
        };
        let more = change("service", Some(12), None);
        let outcome = machine.host.change_room(more, waits, read, None);
        assert_eq!(outcome, Ok(Outcome::Granted));
    }
}

/// Changes a job's hold from 4 to 8 and kills the process that asks before
/// its `step`th system call. None once it had fewer; else whether the change
/// was made, and whether its line was in the record twice.
fn change_killed_at(step: usize) -> Option<(bool, bool)> {
    let machine = Machine::new("kill-change", RULE);
    runs(&machine, "service", room_to_grow(4));
    let say = Say::Change("service".into(), Some(8), None, true);
    let call = kills(&machine, &say, step);
    let at = format!("killed before call {step} ({call:?})");
    // Two that write: the first clears away what was left.
    machine.host.reserve_card(Some(CardNeed::Whole)).unwrap();
    machine.host.reserve_card(None).unwrap();
    let ledger = machine.ledger();
    assert!(ledger.waiting.is_empty(), "{at}");
    assert!(ledger.unwritten.is_empty(), "{at}");
    let has = machine.has("service").0;
    let changed = machine.changed("service");
    match has {
        4 => assert_eq!(changed, [], "{at}"),
        8 => assert!(
            !changed.is_empty() && changed.iter().all(|change| *change == (4, 8)),
            "{at}: {changed:?}"
        ),
        other => panic!("{at}: it has {other}"),
    }
    // Asked for again, it is made once.
    assert_eq!(machine.changes("service", Some(8), None), "granted", "{at}");
    assert_eq!(machine.has("service"), (8, None), "{at}");
    machine.takes("next", memory(8));
    remove_group(&machine.dir, "service");
    machine.host.release("service", Some(0), None).unwrap();
    call.map(|_| (has == 8, changed.len() > 1))
}

#[test]
fn killed_at_any_step_a_change_is_made_or_not_and_the_claim_stays() {
    let left = at_every_step(change_killed_at);
    let count = |is: fn(&(bool, bool)) -> bool| left.iter().filter(|left| is(left)).count();
    assert!(count(|(was_made, _)| !was_made) > 0);
    assert!(count(|(was_made, _)| *was_made) > 0);
    assert!(count(|(_, was_told_twice)| *was_told_twice) > 0);
}

// A broken ledger, made again.

const BROKEN: &str = "{\"version\":5,\"freed\":3,\"gran";

impl Machine {
    fn ledger_file(&self) -> PathBuf {
        self.dir.join("state/ledger.json")
    }

    fn breaks(&self) {
        write_whole(&self.ledger_file(), BROKEN);
    }

    fn breaks_and_repairs(&self) -> Repaired {
        self.breaks();
        self.host.repair().unwrap()
    }

    /// Changes the text of the record.
    fn edits_record(&self, change: impl FnOnce(String) -> String) {
        let file = self.dir.join("claims.jsonl");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, change(text)).unwrap();
    }

    /// The broken ledgers that are kept, by what is in them.
    fn kept(&self) -> Vec<String> {
        let files = std::fs::read_dir(self.dir.join("state")).unwrap();
        let files = files.map(|file| file.unwrap().path());
        let is_kept = |file: &PathBuf| file.to_string_lossy().contains("ledger.broken-");
        let kept = files.filter(is_kept);
        kept.map(|file| std::fs::read_to_string(file).unwrap())
            .collect()
    }
}

/// Without the record's lines that `is_lost` says so of.
fn without(text: &str, is_lost: impl Fn(&str) -> bool) -> String {
    let lines = text.split_inclusive('\n');
    lines.filter(|line| !is_lost(line)).collect()
}

#[test]
fn a_repaired_ledger_has_the_live_jobs_with_their_last_figures_and_starters() {
    let machine = Machine::new("repair", RULE);
    let mut service = machine.gets(
        "service",
        Class::User,
        Needs {
            windows: GIB,
            all_cores: true,
            ..on_card(2, CardNeed::Memory(4 * GIB))
        },
    );
    machine.edit(|ledger| ledger.granted[0].needs.ceiling = 9 * GIB);
    machine.edits_record(|text| {
        let given = format!("\"wsl_ceiling\":{}", 2 * GIB);
        assert!(text.contains(&given));
        text.replace(&given, &format!("\"wsl_ceiling\":{}", 9 * GIB))
    });
    let path = make_group(&machine.dir, "service");
    service.does(Say::Confirm("service".into(), path));
    let mut build = machine.gets("build", Class::Agent, memory(5));
    let path = make_group(&machine.dir, "build");
    build.does(Say::Confirm("build".into(), path));
    for hold in [6, 3] {
        assert_eq!(machine.changes("service", Some(hold), Some(3)), "granted");
    }
    let mut planned = machine.gets("planned", Class::Agent, memory(1));
    let mut gone = machine.gets("gone", Class::Agent, memory(1));
    let path = make_group(&machine.dir, "gone");
    gone.does(Say::Confirm("gone".into(), path));
    let waits = machine.waits("waits", Class::Agent, memory(12));
    machine
        .host
        .reserve_card(Some(CardNeed::Memory(GIB)))
        .unwrap();
    let before = machine.ledger();

    machine.breaks();
    let told = waits.reply();
    let folder = machine.dir.join("state");
    let command = format!("ahjo host repair --state {}", folder.display());
    assert!(told.starts_with("error: Host's ledger is broken"), "{told}");
    assert!(told.contains(&command), "{told}");
    gone.dies();
    remove_group(&machine.dir, "gone");
    let from = clock_ms();
    let repaired = machine.host.repair().unwrap();

    let kept = repaired.kept.unwrap();
    assert_eq!(std::fs::read_to_string(kept).unwrap(), BROKEN);
    assert_eq!((repaired.ended, repaired.record_not_read), (2, None));
    let figures: Vec<_> = repaired.jobs.iter().map(|job| job.figures).collect();
    assert_eq!(figures, [Figures::Record; 2]);

    let ledger = machine.ledger();
    for claim in ["service", "build"] {
        let find = |ledger: &Ledger| {
            let mut granted = ledger.granted.iter();
            granted.find(|grant| grant.claim == claim).unwrap().clone()
        };
        let (was, mut is) = (find(&before), find(&ledger));
        assert!((from..=clock_ms()).contains(&is.granted_at));
        is.granted_at = was.granted_at;
        assert_eq!(is, was);
    }
    assert_eq!(ledger.granted.len(), 2);
    assert_eq!(ledger.card_shared, 3 * GIB);
    assert_eq!((ledger.card_reserved, ledger.waiting.len()), (None, 0));
    assert!(ledger.unseen_end_at > 0 && ledger.unwritten.is_empty());
    for at in [
        ledger.ended_at,
        ledger.windows_ended_at,
        ledger.card_ended_at,
        ledger.memory_given_back_at,
        ledger.card_given_back_at,
    ] {
        assert!((from..=clock_ms()).contains(&at));
    }

    // Once more finds a good one.
    let again = machine.host.repair().unwrap_err();
    assert!(matches!(again, Error::NotEmpty(_)), "{again}");
    assert_eq!(machine.ledger(), ledger);

    // Of the 16 GiB for jobs 3 and 5 are taken, and of the card all.
    let _more = machine.waits("more", Class::Agent, memory(9));
    let _part = machine.waits("part", Class::Agent, on_card(1, CardNeed::Memory(1)));
    assert_eq!(machine.waited_for("part"), [(WaitReason::GpuMemory, false)]);
    machine.takes("rest", memory(8));

    // The one whose starter is dead has its line; the other's says it.
    assert_eq!(machine.released("gone"), [(None, Some(EndedBy::Unknown))]);
    assert_eq!(machine.released("planned"), []);
    let path = make_group(&machine.dir, "planned");
    planned.say(&Say::Confirm("planned".into(), path));
    assert!(planned.reply().contains("has no room"));
    planned.does(Say::Release("planned".into(), None));
    let not_started = (None, Some(EndedBy::NotStarted));
    assert_eq!(machine.released("planned"), [not_started]);
    remove_group(&machine.dir, "build");
    build.does(Say::Release("build".into(), Some(3)));
    let itself = (Some(3), Some(EndedBy::Itself));
    assert_eq!(machine.released("build"), [itself]);
}

/// Its starter waits to confirm it, or had, and has not heard so.
#[test]
fn a_job_behind_its_gate_is_confirmed_in_the_repaired_ledger() {
    for (is_in_record, label) in [(true, "gate"), (false, "gate-lost")] {
        let machine = Machine::new(&format!("repair-{label}"), RULE);
        let mut job = machine.gets("job", Class::Agent, memory(4));
        let path = make_group(&machine.dir, "job");
        if !is_in_record {
            machine.edits_record(|text| without(&text, |line| line.contains("\"granted\"")));
        }
        machine.breaks_and_repairs();
        assert_eq!(machine.has("job"), (4, None));
        job.does(Say::Confirm("job".into(), path));
        remove_group(&machine.dir, "job");
        job.does(Say::Release("job".into(), Some(0)));
        let itself = (Some(0), Some(EndedBy::Itself));
        assert_eq!(machine.released("job"), [itself]);
    }
}

#[test]
fn a_live_scope_the_record_does_not_tell_of_holds_all_it_may() {
    for (limit, hold) in [(Some("3221225472\n"), 3), (Some("max\n"), 16), (None, 16)] {
        let rules = Rules {
            windows_ramp_ms: since_the_start(),
            ..RULE
        };
        let machine = Machine::new(&format!("repair-unknown-{hold}-{}", limit.is_some()), rules);
        runs(&machine, "known", on_card(1, CardNeed::Memory(4 * GIB)));
        let path = make_group(&machine.dir, "unknown");
        if let Some(limit) = limit {
            let file = machine.dir.join("cgroup").join(path).join("memory.max");
            std::fs::write(file, limit).unwrap();
        }
        let repaired = machine.breaks_and_repairs();
        let figures: Vec<_> = repaired.jobs.iter().map(|job| job.figures).collect();
        assert_eq!(figures, [Figures::Record, Figures::NotInRecord]);
        // Beside a part of the card nobody has it whole: it has what is left.
        assert_eq!(machine.has("unknown"), (hold, Some(CardNeed::Memory(0))));
        let ledger = machine.ledger();
        let unknown = ledger
            .granted
            .iter()
            .find(|g| g.claim == "unknown")
            .unwrap();
        assert!(unknown.needs.all_cores);
        assert_eq!(unknown.starter.pid, 0);
        if hold == 16 {
            continue;
        }

        // It may still take any of Windows' memory, for as long as any job is
        // given to take what it said.
        let waits = machine.waits("next", Class::Agent, memory(1));
        assert_eq!(
            machine.waited_for("next"),
            [(WaitReason::WindowsFloor, false)]
        );
        machine.edit(|ledger| {
            for grant in &mut ledger.granted {
                grant.granted_at = 0;
            }
            ledger.freed += 1;
        });
        assert_eq!(waits.reply(), "granted");
        // Of the card there is what the known one gives back, and no more.
        let part = |gib| on_card(1, CardNeed::Memory(gib * GIB));
        let _large = machine.waits("large", Class::Agent, part(5));
        let small = machine.waits("small", Class::Agent, part(4));
        remove_group(&machine.dir, "known");
        machine.passes();
        assert_eq!(small.reply(), "granted");
        assert_eq!(
            machine.waited_for("large"),
            [(WaitReason::GpuMemory, false)]
        );
    }
}

#[test]
fn an_unknown_job_alone_has_the_whole_card() {
    let machine = Machine::new("repair-alone", RULE);
    make_group(&machine.dir, "unknown");
    let repaired = machine.breaks_and_repairs();
    assert_eq!(repaired.jobs[0].program, None);
    assert_eq!(machine.has("unknown"), (16, Some(CardNeed::Whole)));
}

/// The last line is of a change from 4 GiB to 8, cut anywhere.
#[test]
fn a_change_whose_line_is_cut_short_never_leaves_a_job_with_less_than_it_has() {
    let machine = Machine::new("repair-cut", RULE);
    runs(&machine, "service", room_to_grow(4));
    runs(&machine, "other", memory(2));
    assert_eq!(machine.changes("service", Some(8), Some(2)), "granted");
    let whole = std::fs::read(machine.dir.join("claims.jsonl")).unwrap();
    let last = whole[..whole.len() - 1].iter().rposition(|b| *b == b'\n');
    let last = last.unwrap() + 1;
    let ceiling = machine.ledger().granted[0].needs.ceiling / GIB;
    let named = whole[last..]
        .windows(9)
        .position(|part| part == b"\"service\"");
    let named = last + named.unwrap() + 9;
    let cuts = (last + 1..whole.len() - 1).step_by(5);
    for cut in cuts.chain([named - 1, named]) {
        std::fs::write(machine.dir.join("claims.jsonl"), &whole[..cut]).unwrap();
        let repaired = machine.breaks_and_repairs();
        let service = |job: &&ahjo_host::admission::RepairedJob| job.unit.contains("service");
        let service = repaired.jobs.iter().find(service).unwrap();
        assert_eq!(service.figures, Figures::MayHaveChanged, "cut at {cut}");
        assert_eq!(service.needs.hold / GIB, ceiling, "cut at {cut}");
        assert!(service.needs.card.is_some(), "cut at {cut}");
        // Whose line it was can be read, or else it can be anyone's.
        let other = repaired.jobs.iter().find(|job| job.unit.contains("other"));
        let expected = match cut >= named {
            true => Figures::Record,
            false => Figures::MayHaveChanged,
        };
        assert_eq!(other.unwrap().figures, expected, "cut at {cut}");
    }
    std::fs::write(machine.dir.join("claims.jsonl"), &whole).unwrap();
    machine.breaks_and_repairs();
    assert_eq!(machine.has("service"), (8, Some(CardNeed::Memory(2))));

    // The next writer wrote it again, whole.
    let mut mended = whole[..whole.len() - 9].to_vec();
    mended.push(b'\n');
    mended.extend(&whole[last..]);
    std::fs::write(machine.dir.join("claims.jsonl"), &mended).unwrap();
    machine.breaks_and_repairs();
    assert_eq!(machine.has("service"), (8, Some(CardNeed::Memory(2))));
}

/// The change got no further than the ledger, and that is broken after it.
#[test]
fn a_change_that_only_the_broken_ledger_shows_gives_its_job_the_most() {
    let machine = Machine::new("repair-unwritten", RULE);
    runs(&machine, "service", room_to_grow(2));
    runs(&machine, "other", memory(1));
    let ceiling = machine.ledger().granted[0].needs.ceiling / GIB;
    let record = machine.dir.join("claims.jsonl");
    let aside = machine.dir.join("aside");
    std::fs::rename(&record, &aside).unwrap();
    std::fs::create_dir(&record).unwrap();
    assert_eq!(machine.changes("service", Some(12), None), "granted");
    let whole = std::fs::read_to_string(machine.ledger_file()).unwrap();
    std::fs::remove_dir(&record).unwrap();
    std::fs::rename(&aside, &record).unwrap();

    let lacks = |part: &str| {
        assert_eq!(whole.matches(part).count(), 1, "{part}");
        whole.replace(part, "")
    };
    let line = whole.find("{\"v\":").unwrap();
    let event = whole.find("\"event\":\"changed\"").unwrap();
    let end = whole.len() - 1;
    let (known, any) = (Figures::Record, Figures::MayHaveChanged);
    for (text, other, what) in [
        (whole[..end].to_owned(), known, "the last brace"),
        (whole[..event + 9].to_owned(), known, "from the event on"),
        (whole[..line + 9].to_owned(), any, "from the claim on"),
        (
            lacks("\"lost\":0,\"event\":\"changed\","),
            known,
            "the event",
        ),
        (
            lacks("{\"v\":1,")[..end - 7].to_owned(),
            any,
            "the beginning",
        ),
    ] {
        write_whole(&machine.ledger_file(), &text);
        let repaired = machine.host.repair().unwrap();
        let jobs = repaired.jobs.iter();
        let has: Vec<_> = jobs
            .map(|job| (job.figures, job.needs.hold / GIB))
            .collect();
        assert_eq!(has, [(other, 1), (any, ceiling)], "without {what}");
    }

    // Lines of anything else change no figure.
    let asked = whole.replace("\"changed\"", "\"waited\"");
    write_whole(&machine.ledger_file(), &asked[..end]);
    let repaired = machine.host.repair().unwrap();
    assert!(repaired.jobs.iter().all(|job| job.figures == known));
}

/// Of a line that is damaged within, and not only cut, no word is certain.
#[test]
fn a_damaged_line_may_have_changed_every_job_before_it() {
    let machine = Machine::new("repair-damaged", RULE);
    runs(&machine, "one", room_to_grow(2));
    runs(&machine, "two", memory(1));
    let record = machine.dir.join("claims.jsonl");
    let whole = std::fs::read_to_string(&record).unwrap();
    let begins = r#"{"v":1,"boot_id":"b","#;
    let next = r#"{"event":"asked","v":1,"boot_id":"b","claim":"h","at":1,"lost":0}"#;
    let nuls = "\0".repeat(200);
    let any = Figures::MayHaveChanged;
    for (line, expected, what) in [
        (format!("{begins}\"claim\":\"one\",{nuls}"), any, "NULs"),
        (
            format!("{begins}\"claim\":\"h\",\"at\":1,\"lost\":0,\"event\":\"asked\",{nuls}"),
            any,
            "NULs after the event",
        ),
        (
            format!("{begins}\"claim\":\"one\",{next}"),
            any,
            "a second claim",
        ),
        (format!("{begins}{next}"), any, "a second beginning"),
        // It says of no figure, whosever it is.
        (
            r#"{"event":"granted","v":1,"boot"#.to_owned(),
            Figures::Record,
            "granted, cut before its claim",
        ),
    ] {
        std::fs::write(&record, format!("{whole}{line}\n")).unwrap();
        let repaired = machine.breaks_and_repairs();
        let figures: Vec<_> = repaired.jobs.iter().map(|job| job.figures).collect();
        assert_eq!(figures, [expected; 2], "{what}");
    }
}

/// A line that says no figures is cut: they are known all the same.
#[test]
fn another_line_cut_short_costs_no_job_its_figures() {
    let machine = Machine::new("repair-cut-other", RULE);
    runs(&machine, "runs", memory(4));
    runs(&machine, "done", memory(1));
    remove_group(&machine.dir, "done");
    machine.host.release("done", Some(0), None).unwrap();
    let mut ends = machine.gets("ends", Class::Agent, memory(1));
    let path = make_group(&machine.dir, "ends");
    ends.does(Say::Confirm("ends".into(), path));
    remove_group(&machine.dir, "ends");
    ends.does(Say::Release("ends".into(), Some(0)));
    ends.dies();
    machine.edits_record(|text| text[..text.len() - 20].to_owned());
    let repaired = machine.breaks_and_repairs();
    assert_eq!(repaired.jobs[0].figures, Figures::Record);
    assert_eq!(repaired.ended, 1, "the end of the other is there");
    let text = std::fs::read_to_string(machine.dir.join("claims.jsonl")).unwrap();
    let last: ClaimLine = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(last.claim, "ends");
    let ClaimEvent::Released { ended_by, .. } = last.event else {
        panic!("{last:?}");
    };
    assert_eq!(ended_by, Some(EndedBy::Unknown));

    machine.edits_record(|text| {
        let asked = without(&text, |line| !line.contains("\"asked\""));
        let cut = r#"{"v":1,"boot_id":"b","claim":"runs","at":1,"lost":0,"event":"waited","re"#;
        asked + cut
    });
    let repaired = machine.breaks_and_repairs();
    assert_eq!(repaired.jobs[0].figures, Figures::Record);
    assert_eq!(machine.has("runs"), (4, None));
}

/// A crash between record and ledger has lines written a second time.
#[test]
fn a_change_told_again_after_a_later_one_does_not_count() {
    let machine = Machine::new("repair-twice", RULE);
    runs(&machine, "service", room_to_grow(2));
    for hold in [3, 7] {
        assert_eq!(machine.changes("service", Some(hold), None), "granted");
    }
    machine.edits_record(|text| {
        let first = text.lines().find(|line| line.contains("\"changed\""));
        format!("{text}{}\n", first.unwrap())
    });
    machine.breaks_and_repairs();
    assert_eq!(machine.has("service"), (7, None));
}

#[test]
fn a_record_that_cannot_be_read_leaves_every_job_with_the_most() {
    let machine = Machine::new("repair-record", RULE);
    runs(&machine, "one", memory(2));
    runs(&machine, "two", memory(2));
    let record = machine.dir.join("claims.jsonl");
    std::fs::remove_file(&record).unwrap();
    for is_a_folder in [false, true] {
        if is_a_folder {
            std::fs::create_dir(&record).unwrap();
        }
        let repaired = machine.breaks_and_repairs();
        assert!(repaired.record_not_read.is_some());
        let figures: Vec<_> = repaired.jobs.iter().map(|job| job.figures).collect();
        assert_eq!(figures, [Figures::NotInRecord; 2]);
        for claim in ["one", "two"] {
            assert_eq!(machine.has(claim), (16, Some(CardNeed::Memory(0))));
        }
    }
}

/// After a restart the pid of a starter is another's: here this test's.
#[test]
fn a_starters_pid_used_again_is_not_the_starter() {
    let machine = Machine::new("repair-pid", RULE);
    for claim in ["now", "earlier", "other-boot"] {
        machine.takes(claim, memory(1));
    }
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    machine.edits_record(|text| {
        let lines = text.lines().map(|line| {
            let mut line: serde_json::Value = serde_json::from_str(line).unwrap();
            match line["claim"].as_str().unwrap() {
                // Asked before this process was there.
                "earlier" => line["at"] = 1.into(),
                "other-boot" => line["boot_id"] = "another".into(),
                _ => assert_eq!(line["boot_id"], boot.trim()),
            }
            format!("{line}\n")
        });
        lines.collect()
    });
    assert_eq!(machine.breaks_and_repairs().ended, 3);
    let ended = machine.ledger().ended;
    let [now] = &ended[..] else {
        panic!("{ended:?}");
    };
    assert_eq!(now.claim, "now");
    assert_eq!(now.starter.pid, std::process::id());
    let unknown = (None, Some(EndedBy::Unknown));
    for claim in ["earlier", "other-boot"] {
        assert_eq!(machine.released(claim), [unknown]);
    }
    // Others' lines in the record are not Host's to end.
    assert_eq!(machine.released("now"), []);
}

/// The clock was set 10 minutes on since it asked.
#[test]
fn a_live_jobs_starter_is_known_whatever_the_clock_says() {
    let machine = Machine::new("repair-clock", RULE);
    let mut job = machine.gets("job", Class::Agent, memory(4));
    let path = make_group(&machine.dir, "job");
    job.does(Say::Confirm("job".into(), path));
    machine.edits_record(|text| asked_earlier(&text, 10 * MINUTE));
    machine.breaks_and_repairs();
    remove_group(&machine.dir, "job");
    machine.passes();
    assert_eq!(machine.released("job"), []);
    job.does(Say::Release("job".into(), Some(3)));
    let itself = (Some(3), Some(EndedBy::Itself));
    assert_eq!(machine.released("job"), [itself]);
}

/// Its pid is another's now, who lives on: here this test's.
#[test]
fn whoever_is_taken_for_a_live_jobs_starter_holds_no_room() {
    let machine = Machine::new("repair-stranger", RULE);
    runs(&machine, "job", memory(12));
    machine.edits_record(|text| asked_earlier(&text, 60 * MINUTE));
    machine.breaks_and_repairs();
    assert_eq!(machine.ledger().granted[0].starter.pid, std::process::id());
    remove_group(&machine.dir, "job");
    machine.takes("next", memory(16));
}

/// Moves all the record's lines back in time.
fn asked_earlier(text: &str, by: u64) -> String {
    let lines = text.lines().map(|line| {
        let mut line: serde_json::Value = serde_json::from_str(line).unwrap();
        line["at"] = (line["at"].as_u64().unwrap() - by).into();
        format!("{line}\n")
    });
    lines.collect()
}

/// As where settings.toml names another slice than the jobs run in.
#[test]
fn a_repair_tells_of_jobs_it_does_not_find_whose_starters_live() {
    let machine = Machine::new("repair-slice", RULE);
    runs(&machine, "runs", memory(4));
    let mut dead = machine.gets("dead", Class::Agent, memory(1));
    let path = make_group(&machine.dir, "dead");
    dead.does(Say::Confirm("dead".into(), path));
    dead.dies();
    let cgroups = machine.dir.join("cgroup");
    std::fs::rename(cgroups.join(SLICE), cgroups.join("other.slice")).unwrap();
    let repaired = machine.breaks_and_repairs();
    assert_eq!(repaired.jobs, []);
    assert_eq!(repaired.slice, Path::new(SLICE));
    assert_eq!((repaired.ended, repaired.ended_with_starter), (2, 1));

    // Set right, as it says.
    std::fs::rename(cgroups.join("other.slice"), cgroups.join(SLICE)).unwrap();
    std::fs::remove_file(machine.ledger_file()).unwrap();
    machine.host.repair().unwrap();
    assert_eq!(machine.has("runs"), (4, None));
}

#[test]
fn nothing_is_given_by_what_was_read_before_a_repair() {
    let machine = Machine::new("repair-stale", RULE);
    runs(&machine, "runs", memory(4));
    let stale = readings(&machine.dir, &machine.ledger());
    machine.breaks_and_repairs();
    // Neither are the estimates: they may lack an end.
    assert!(machine.ledger().unseen_end_at > 0);
    let mut looks = 0;
    let outcome = asks_reading(&machine, "next", memory(1), |n, _, read| {
        looks = n;
        if n == 1 { stale.clone() } else { read }
    });
    assert_eq!((outcome, looks), (Ok(Outcome::Granted), 2));
}

#[test]
fn a_ledger_that_is_gone_is_made_again_with_the_jobs_in_it() {
    let machine = Machine::new("repair-gone", RULE);
    runs(&machine, "runs", memory(4));
    std::fs::write(
        machine.dir.join("cgroup").join(SLICE).join("cgroup.events"),
        "populated 1\n",
    )
    .unwrap();
    std::fs::remove_file(machine.ledger_file()).unwrap();
    let refused = machine.host.create().unwrap_err().to_string();
    assert!(refused.contains("ahjo host repair"), "{refused}");
    assert_eq!(machine.host.repair().unwrap().kept, None);
    assert_eq!(machine.has("runs"), (4, None));
}

#[test]
fn a_repair_refuses_what_it_may_not_or_cannot_judge_and_changes_nothing() {
    let machine = Machine::new("repair-refuses", RULE);
    runs(&machine, "runs", memory(4));
    let good = std::fs::read_to_string(machine.ledger_file()).unwrap();
    let newer = good.replace("\"version\":5", "\"version\":6");
    let older = good.replace("\"version\":5", "\"version\":4");
    let refuses = |text: &str, words: &str| {
        write_whole(&machine.ledger_file(), text);
        let record = machine.record();
        let error = machine.host.repair().unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
        let now = std::fs::read_to_string(machine.ledger_file()).unwrap();
        assert_eq!(now, text);
        assert_eq!(machine.kept(), Vec::<String>::new());
        assert_eq!(machine.record(), record);
    };
    refuses(&good, "can be read and is not broken");
    refuses(&newer, "is of version 6");
    refuses(&newer[..newer.len() / 2], "is of version 6");
    refuses(&older, "is of version 4");

    let scope = machine.dir.join("cgroup").join(group_path("runs"));
    std::fs::write(scope.join("cgroup.events"), "frozen 0\n").unwrap();
    refuses(BROKEN, "which jobs run cannot be told");
    std::fs::write(scope.join("cgroup.events"), "populated 1\n").unwrap();
    std::fs::remove_file(machine.dir.join("cgroup/cgroup.procs")).unwrap();
    refuses(BROKEN, "which jobs run cannot be told");
    std::fs::write(machine.dir.join("cgroup/cgroup.procs"), "").unwrap();

    // The disk does not give it.
    std::fs::remove_file(machine.ledger_file()).unwrap();
    std::fs::create_dir(machine.ledger_file()).unwrap();
    let error = machine.host.repair().unwrap_err();
    assert!(matches!(error, Error::Unreadable { .. }), "{error}");
    assert!(!error.to_string().contains("ahjo host repair"), "{error}");
}

/// Kills a repair before its `step`th system call. None once it had fewer;
/// else whether the new ledger was in place.
fn repair_killed_at(step: usize) -> Option<bool> {
    let machine = Machine::new("kill-repair", RULE);
    runs(&machine, "runs", on_card(4, CardNeed::Memory(GIB)));
    let mut ended = machine.gets("ended", Class::Agent, memory(1));
    ended.dies();
    machine.breaks();
    let call = kills(&machine, &Say::Repair, step);
    let at = format!("killed before call {step} ({call:?})");
    let is_made = machine.host.show().is_ok();
    match is_made {
        true => assert_eq!(machine.kept(), [BROKEN], "{at}"),
        false => {
            let left = std::fs::read_to_string(machine.ledger_file()).unwrap();
            assert_eq!(left, BROKEN, "{at}");
            machine.host.repair().unwrap();
        }
    }
    assert_eq!(machine.kept(), [BROKEN], "{at}: kept once");
    machine.passes();
    machine.host.reserve_card(Some(CardNeed::Whole)).unwrap();
    machine.host.reserve_card(None).unwrap();
    assert_eq!(machine.granted(), ["runs"], "{at}");
    assert_eq!(machine.has("runs"), (4, Some(CardNeed::Memory(1))), "{at}");
    assert!(machine.ledger().unwritten.is_empty(), "{at}");
    let released = machine.released("ended");
    assert!(!released.is_empty(), "{at}");
    let unknown = (None, Some(EndedBy::Unknown));
    assert!(released.iter().all(|end| *end == unknown), "{at}");
    call.map(|_| is_made)
}

#[test]
fn killed_at_any_step_a_repair_loses_neither_ledger_and_can_be_asked_again() {
    let left = at_every_step(repair_killed_at);
    assert!(left.contains(&true) && left.contains(&false));
}

/// Whoever comes while it is made waits for it: the lock is one.
#[test]
fn of_two_repairs_at_once_one_makes_the_ledger() {
    let machine = Machine::new("repair-two", RULE);
    runs(&machine, "runs", memory(4));
    machine.breaks();
    let lock = std::fs::File::open(machine.dir.join("state/ledger.lock")).unwrap();
    lock.lock().unwrap();
    let mut both = [machine.job(), machine.job()];
    for job in &mut both {
        job.say(&Say::Repair);
    }
    lock.unlock().unwrap();
    let mut replies = both.each_ref().map(Job::reply);
    replies.sort();
    assert_eq!(replies[0], "done");
    assert!(replies[1].contains("is not broken"), "{replies:?}");
    assert_eq!(machine.kept(), [BROKEN]);
}
