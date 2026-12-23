//! Host's admission ledger with real processes: each job that asks is this
//! test binary run again as [`child`], told what to do line by line. The
//! machine it asks for is made up: a cgroup tree of plain folders, and
//! readings a test writes.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ahjo_admission::{CardNeed, Class, Needs, Settings, Shortfall};
use ahjo_host::admission::{
    Admission, Ages, Ask, Asker, Card, Error, Ledger, Outcome, Pool, Readings, Taken,
};
use ahjo_host_contract::claims::{self, ClaimEvent, ClaimLine, EndedBy, Refusal, WaitReason};
use ahjo_host_contract::record::{Measured, UserRef};
use inotify::{Inotify, WatchMask};
use serde::{Deserialize, Serialize};

const GIB: u64 = 1 << 30;
const MINUTE: u64 = 60_000;
const SLICE: &str = "jobs.slice";
const DIR: &str = "AHJO_ADMISSION_DIR";
const RULES: &str = "AHJO_ADMISSION_RULES";
const TRACED: &str = "AHJO_ADMISSION_TRACED";

/// What a test sets of the limits and the clock. By default nobody looks
/// again of themselves within a test's time: only the ledger wakes them.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Rules {
    pool: u64,
    front_after_ms: u64,
    repeated_within_ms: u64,
    look_ms: u64,
    repeat_ms: u64,
}

const RULE: Rules = Rules {
    pool: 16 * GIB,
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

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis() as u64
}

fn taken<T>(value: T) -> Option<Taken<T>> {
    Some(Taken { at: now(), value })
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
            windows_ramp_ms: 3 * MINUTE,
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
        look_every: Duration::from_millis(rules.look_ms),
        repeat_every: Duration::from_millis(rules.repeat_ms),
        tell: |why| eprintln!("{why}"),
    }
}

/// Every group answers that it holds nothing yet.
fn readings(dir: &Path, ledger: &Ledger) -> Readings {
    let says: Says =
        serde_json::from_slice(&std::fs::read(dir.join("says.json")).unwrap()).unwrap();
    let held: BTreeMap<String, Option<u64>> = ledger
        .granted
        .iter()
        .map(|grant| (grant.claim.clone(), Some(0)))
        .collect();
    Readings {
        windows_available: taken(says.windows),
        card: taken(Card {
            total: 16 * GIB,
            free: says.card_free,
        }),
        pool: taken(Pool { held, other: 0 }),
        wsl_available: taken(says.wsl),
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
    /// Heard while it waits.
    Stop,
    /// Asks for `Needs`, runs in a group of its own and ends. With a number,
    /// it stays until that many run at once or nobody waits.
    Run(String, Needs, Option<usize>),
}

fn write_whole(file: &Path, text: &str) {
    let beside = file.with_extension("new");
    std::fs::write(&beside, text).unwrap();
    std::fs::rename(beside, file).unwrap();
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
        if std::env::var_os(TRACED).is_some() {
            libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0);
            libc::raise(libc::SIGSTOP);
        }
    }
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
            Say::Wait(claim, class, needs) => match wait(&claim, class, needs) {
                Ok(Outcome::Granted) => "granted".into(),
                Ok(Outcome::Refused(short)) => format!("refused: {}", told(&short)),
                Ok(Outcome::Stopped) => "stopped".into(),
                Err(error) => format!("error: {error}"),
            },
            Say::Confirm(claim, path) => done(host.confirm(&claim, &path)),
            Say::Release(claim, exit) => done(host.release(&claim, exit)),
            Say::GiveUp(claim) => done(host.give_up(&claim)),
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
                done(host.release(&claim, Some(0)))
            }
        };
        eprintln!("> {reply}");
    }
}

fn told(short: &Shortfall) -> String {
    let available = short.available.map(|available| available / GIB);
    format!("{:?} {} of {available:?}", short.limit, short.needed / GIB)
}

#[track_caller]
fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let last = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(30));
    while !is_so() {
        assert!(Instant::now() < last, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(3));
    }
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

    fn takes(&self, claim: &str, needs: Needs) {
        assert_eq!(self.asks_itself(claim, needs), Ok(Outcome::Granted));
    }

    fn until_waiting(&self, claim: &str) {
        until(&format!("{claim} to wait"), || {
            let ledger = self.ledger();
            let is_waiting = ledger.waiting.iter().any(|waiting| waiting.claim == claim);
            // And the record says so.
            is_waiting && ledger.unwritten.is_empty()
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
                ClaimEvent::Released { exit, ended_by } => Some((exit, ended_by)),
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
        front_after_ms: 400,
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

/// Room is kept for a request this long after it asked, and one whose
/// process has been stopped this long is passed over.
const AT_THE_FRONT: Rules = Rules {
    front_after_ms: 200,
    repeated_within_ms: 3_000,
    look_ms: 30,
    repeat_ms: 60,
    ..RULE
};

/// A large request that has come to the front behind a job of 8 GiB.
fn at_the_front(machine: &Machine) -> Job {
    machine.takes("first", memory(8));
    let large = machine.waits("large", Class::Agent, memory(14));
    let asked_at = machine.ledger().waiting[0].asked_at;
    until("it to be at the front", || {
        now() > asked_at + AT_THE_FRONT.front_after_ms
    });
    large
}

/// Scenario 4, while it runs.
#[test]
fn a_request_that_waited_long_starts_before_later_ones_of_its_class() {
    let machine = Machine::new("front", AT_THE_FRONT);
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
    let machine = Machine::new("stopped", AT_THE_FRONT);
    let large = at_the_front(&machine);
    let small = machine.waits("small", Class::Agent, memory(4));
    assert_eq!(machine.waited_for("small"), [(WaitReason::Pool, true)]);
    large.stops();
    assert_eq!(small.reply(), "granted");
    let ledger = machine.ledger();
    let small = ledger.granted.iter().find(|grant| grant.claim == "small");
    let silent = small.unwrap().granted_at - ledger.waiting[0].repeated_at;
    assert!(silent > AT_THE_FRONT.repeated_within_ms, "{silent} ms");
    // It keeps its place, and has it again once it goes on.
    large.signal(libc::SIGCONT);
    until("it to say it still waits", || {
        machine.ledger().waiting[0].repeated_at > ledger.waiting[0].repeated_at
    });
}

/// Scenario 5.
#[test]
fn the_users_request_starts_before_an_agents_at_the_front() {
    let machine = Machine::new("user-first", AT_THE_FRONT);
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
    let newer = changed(&|ledger| ledger["version"] = 2.into());
    let twice = changed(&|ledger| {
        let grant = ledger["granted"][0].clone();
        ledger["granted"].as_array_mut().unwrap().push(grant);
    });
    let endless = changed(&|ledger| ledger["granted"][0]["needs"]["hold"] = u64::MAX.into());
    let card = changed(&|ledger| ledger["card_shared"] = 1.into());
    let unknown = changed(&|ledger| ledger["more"] = 1.into());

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
        assert!(matches!(error, Error::Unreadable { .. }), "{error}");
    }
    for (bytes, what) in [
        (&twice, "twice"),
        (&endless, "endless"),
        (&card, "card"),
        (&unknown, "unknown"),
    ] {
        let error = refuses(bytes, what);
        assert!(matches!(error, Error::Unreadable { .. }), "{what}: {error}");
    }
    let error = refuses(&newer, "newer");
    assert!(
        matches!(error, Error::OtherVersion { version: 2, .. }),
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
            .starts_with("error: Host's ledger is of version 2")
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
    assert_eq!(reads(), 2);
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

/// A file of version 1 is read for as long as that is the version: a change
/// of its words, in the decision's types too, is a new one.
#[test]
fn the_ledgers_words_are_those_of_its_version() {
    let machine = Machine::new("words", RULE);
    let starter = r#"{"boot_id":"b","pid":7,"started":9}"#;
    let text = format!(
        r#"{{"version":1,"freed":3,"granted":[{{"claim":"a","class":"user","granted_at":5,"needs":{{"hold":1,"ceiling":2,"windows":3,"card":{{"memory":4}},"all_cores":true}},"starter":{starter},"unit":"host-a.scope","group":{{"boot_id":"b","path":"jobs.slice/host-a.scope","inode":8}}}}],"waiting":[{{"claim":"c","class":"can_wait","asked_at":1,"repeated_at":2,"needs":{{"hold":1,"ceiling":1,"windows":0,"card":"whole","all_cores":false}},"starter":{starter},"unit":null,"waited_for":[["gpu_busy",false]]}}],"ended":[{{"claim":"e","starter":{starter}}}],"card_reserved":"whole","card_shared":4,"unwritten":[{{"v":1,"boot_id":"b","claim":"e","at":1,"lost":0,"event":"released","exit":0,"ended_by":"self"}}]}}"#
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
    let mut machine = Machine::new("old", RULE);
    machine.host.ages = Ages {
        windows: 4 * MINUTE,
        card: 3 * MINUTE,
        pool: 2 * MINUTE,
        wsl: MINUTE,
    };
    let needs = on_card(1, CardNeed::Memory(GIB));
    let waits = |name: &str, spoil: &dyn Fn(&mut Readings), reason: WaitReason| {
        let (stop, _) = std::os::unix::net::UnixStream::pair().unwrap();
        let read = |ledger: &Ledger| {
            let mut readings = readings(&machine.dir, ledger);
            spoil(&mut readings);
            readings
        };
        let ask = ask(name, Class::Agent, needs.clone());
        let outcome = machine.host.wait(ask, read, Some(stop.as_fd()));
        assert_eq!(outcome, Ok(Outcome::Stopped), "{name}");
        assert_eq!(machine.waited_for(name), [(reason, false)], "{name}");
    };
    fn aged<T>(taken: &mut Option<Taken<T>>, minutes: u64) {
        taken.as_mut().unwrap().at -= minutes * MINUTE + 1;
    }
    waits(
        "wsl",
        &|r| aged(&mut r.wsl_available, 1),
        WaitReason::WslSilent,
    );
    waits("pool", &|r| aged(&mut r.pool, 2), WaitReason::PoolSilent);
    waits("card", &|r| aged(&mut r.card, 3), WaitReason::GpuSilent);
    waits(
        "windows",
        &|r| aged(&mut r.windows_available, 4),
        WaitReason::WindowsSilent,
    );
    waits("none", &|r| r.wsl_available = None, WaitReason::WslSilent);
    waits(
        "ahead",
        &|r| r.wsl_available.as_mut().unwrap().at += 60 * MINUTE,
        WaitReason::WslSilent,
    );
    machine.takes("fresh", needs.clone());

    // A job whose group did not answer: what it holds is not known.
    machine.takes("runs", memory(1));
    waits(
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

/// Follows the [`child`] this thread has just started with [`TRACED`] set,
/// calling `at` before each of its system calls from the first time it takes
/// the ledger's lock, with the thread's id and the call's number. Ends when
/// `at` says to let go, or the process is gone.
fn follow(child: &Child, mut at: impl FnMut(i32, i64) -> Follow) {
    let pid = child.id() as i32;
    let mut has_begun = false;
    loop {
        let mut status = 0;
        // The children of this thread alone: other tests have theirs.
        // SAFETY: `status` is there for the call.
        let thread = unsafe { libc::waitpid(-1, &mut status, libc::__WALL | libc::__WNOTHREAD) };
        assert!(thread > 0, "{}", std::io::Error::last_os_error());
        if !libc::WIFSTOPPED(status) {
            if thread == pid {
                return;
            }
            continue;
        }
        let signal = libc::WSTOPSIG(status);
        let mut pass_on = 0;
        // SAFETY: `thread` has stopped for this thread, which follows it.
        unsafe {
            if signal == libc::SIGSTOP {
                let options = libc::PTRACE_O_TRACESYSGOOD | libc::PTRACE_O_EXITKILL;
                libc::ptrace(libc::PTRACE_SETOPTIONS, thread, 0, options);
            } else if signal == libc::SIGTRAP | 0x80 {
                let mut info: libc::ptrace_syscall_info = std::mem::zeroed();
                let size = std::mem::size_of_val(&info);
                let read = libc::ptrace(libc::PTRACE_GET_SYSCALL_INFO, thread, size, &mut info);
                assert!(read > 0, "{}", std::io::Error::last_os_error());
                if info.op == libc::PTRACE_SYSCALL_INFO_ENTRY {
                    let call = info.u.entry.nr as i64;
                    has_begun |= call == libc::SYS_flock;
                    if has_begun && let Follow::LetGo = at(thread, call) {
                        libc::ptrace(libc::PTRACE_DETACH, thread, 0, 0);
                        return;
                    }
                }
            } else {
                pass_on = signal;
            }
            // Fails when it was killed, which the next wait tells.
            libc::ptrace(libc::PTRACE_SYSCALL, thread, 0, pass_on);
        }
    }
}

enum Follow {
    On,
    LetGo,
}

/// Runs a job from its asking to its release and kills the process before
/// its `step`th system call. Whether it got that far, and whether the record
/// had a line of it twice; what is left is checked.
fn killed_at(step: usize) -> Option<Left> {
    let machine = Machine::new("kill", RULE);
    let mut child = machine
        .command("rules.json")
        .env(TRACED, "1")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let run = Say::Run("job".into(), memory(16), None);
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{}", serde_json::to_string(&run).unwrap()).unwrap();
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
        Follow::On
    });
    // `follow` has seen it end already.
    let _ = child.wait();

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

#[test]
fn killed_at_any_step_a_job_leaves_a_whole_ledger_and_loses_no_line() {
    const THREADS: usize = 8;
    let left: Vec<Left> = std::thread::scope(|all| {
        let threads: Vec<_> = (0..THREADS)
            .map(|first| {
                all.spawn(move || {
                    let steps = (first..).step_by(THREADS);
                    steps.map_while(killed_at).collect::<Vec<Left>>()
                })
            })
            .collect();
        let left = threads.into_iter().map(|thread| thread.join().unwrap());
        left.flatten().collect()
    });
    let count = |is: fn(&Left) -> bool| left.iter().filter(|left| is(left)).count();
    // Before the first write, between ledger and record, and between the
    // record and the ledger that says it is there: each was met.
    assert!(count(|left| !left.was_known) > 0);
    assert!(count(|left| left.had_unwritten) > 0);
    assert!(count(|left| left.was_told_twice) > 0);
    eprintln!("killed at {} steps", left.len());
}

#[test]
fn ctrl_z_waits_until_the_lock_is_let_go() {
    let machine = Machine::new("ctrl-z", RULE);
    let mut command = machine.command("rules.json");
    command.env(TRACED, "1");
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
            Follow::LetGo
        }
        false => Follow::On,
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
