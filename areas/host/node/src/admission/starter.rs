//! Starts a job once it has room, and stays beside it until it has ended.
//!
//! The job waits behind a gate ([`super::gate`]) in its own scope, and the
//! gate says that it is there and opens only once the ledger says that scope
//! holds the grant. So a starter killed at any moment leaves no job, or a job
//! with its grant. The starter is outside the scope: it measures the job,
//! passes on what the job is asked, and ends as the job ended.

use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use ahjo_admission::estimate::Ended;
use ahjo_admission::{CardNeed, Refused};
use ahjo_host_contract::claims::{FigureFrom, GpuNeed, JobMeasured};

use super::scope::{COULD_NOT_START, OPEN, READY, Scope, Scopes, become_it};
use super::signals::{Heard, Signals, die_of, sleep};
use super::{
    Admission, Ask, Error, Grant, Outcome, Reads, Sccache, Standing, identity, needs, words,
};
use crate::host::disk;
use crate::meter::cgroup;

/// Tells a job its claim's id, for the record of what it asks in turn. It is
/// no proof of being in that job: a daemon takes its environment along.
pub const CLAIM_VARIABLE: &str = "HOST_CLAIM";

/// Tells a job the folder its claim is in, for what it asks in turn.
pub const STATE_VARIABLE: &str = "HOST_STATE";

pub(super) const NO_ROOM: i32 = 75;
pub(super) const LEDGER_UNREADABLE: i32 = 69;

/// Between looks for a group that is about to appear, or to end.
const SOON: Duration = Duration::from_millis(5);
/// A shorter wait for room is not worth a line at the start.
const WAIT_TOLD_FROM: Duration = Duration::from_secs(10);
/// How long sccache's server may take to start.
const SCCACHE_WITHIN: Duration = Duration::from_secs(60);
/// How long a job that left something running is waited for without a word.
const QUIET: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub struct Starter<S> {
    /// Its [`Admission::job_slice`] is where the scopes are made.
    pub admission: Admission,
    pub scopes: S,
    /// The program that calls [`super::gate`] with the arguments added here.
    pub gate: Vec<OsString>,
    /// How long a scope may take to appear.
    pub appears_within: Duration,
    pub sample_every: Duration,
    /// Free bytes on the disk this process starts on, below which no job that
    /// uses every core begins.
    pub disk_floor: u64,
    pub sccache: Option<Sccache>,
}

pub struct Job {
    /// Its unit is the starter's to name.
    pub ask: Ask,
    pub command: Vec<OsString>,
    /// The group this process is in ([`own_group`]).
    pub own_group: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    /// By a signal: the job, or this process before there was a job.
    Signal(i32),
}

/// The most that was seen, in bytes; none where nothing was read. A job's
/// group goes as the job ends, so its last moment may have had more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Peak {
    /// Memory that cannot be dropped.
    pub held: Option<u64>,
    /// Swap and the files mapped into its processes, together.
    pub beside: Option<u64>,
    /// All memory, as the kernel counts it.
    pub touched: Option<u64>,
    /// It reached its ceiling, if only with file cache.
    pub hit_ceiling: bool,
    pub was_killed_for_memory: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobEnd {
    pub exit: Exit,
    pub peak: Peak,
}

/// Why no job began.
enum NotStarted {
    ToldToStop(i32),
    Failed(String),
}

/// The job's first process: `systemd-run`, then the gate, then the job.
pub(super) struct First {
    pub child: Child,
    /// A pidfd: it can be read once the process has ended, and never means a
    /// later process with the same pid.
    pub process: OwnedFd,
}

impl<S: Scopes> Starter<S> {
    /// Waits for room, runs the job and returns once every process of it has
    /// ended and its room is given back. The caller is then to end as it says
    /// ([`Exit::leave`]).
    ///
    /// A job asked for inside a job that has room uses that room: this
    /// process becomes it, and returns only if it cannot.
    pub fn run(&self, mut job: Job, read: impl Reads, signals: &Signals) -> JobEnd {
        let unmeasured = |exit| JobEnd {
            exit,
            peak: Peak::default(),
        };
        let fails = |code, why: &dyn std::fmt::Display| {
            (self.admission.tell)(&why.to_string());
            unmeasured(Exit::Code(code))
        };
        let Some(program) = job.command.first().cloned() else {
            return fails(COULD_NOT_START, &"There is no command to start");
        };
        let outer = match &job.own_group {
            Some(own) => self.admission.around(own),
            None => Ok(None),
        };
        match outer {
            Err(error) => return fails(error.exit_code(), &error),
            Ok(None) => {}
            Ok(Some(outer)) => {
                if let Some(why) = needs_more(&job.ask, &outer) {
                    return fails(NO_ROOM, &why);
                }
                let mut command = Command::new(&program);
                command.args(&job.command[1..]);
                signals.leave_to(&mut command);
                return unmeasured(Exit::Code(become_it(&mut command)));
            }
        }

        // Before the wait, which can be long.
        if let Some(why) = self.scopes.fail(signals.as_fd()) {
            return match signals.next() {
                Some(heard) => unmeasured(Exit::Signal(heard.number)),
                None => fails(
                    COULD_NOT_START,
                    &format!("No job can be started now: {why}"),
                ),
            };
        }

        let tell = |words: String| (self.admission.tell)(&words);
        let name = job.ask.asker.program_name().to_owned();
        let declared = job.ask.asker.declared.clone();
        let needs = job.ask.needs.clone();
        let from = job.ask.from.as_ref().map(|from| from.wsl_memory.clone());
        let from = from.unwrap_or(FigureFrom::Declared);
        let claim = job.ask.claim.clone();
        let unit = crate::meter::host_unit(&claim);
        let ceiling = needs.ceiling;
        let kind = needs::kind_of(&job.ask.asker.project_folder, &job.ask.asker.program);
        job.ask.unit = Some(unit.clone());
        let stop = Some(signals.as_fd());
        if needs.hold == self.admission.limits.pool {
            tell(words::takes_the_pool(&name, &from));
        }
        let asked = Instant::now();
        match signals.stoppable(|| self.admission.wait(job.ask, read, stop)) {
            Ok(Outcome::Granted) => {
                let waited = asked.elapsed();
                if waited >= WAIT_TOLD_FROM {
                    tell(words::waited(waited.as_secs()));
                }
            }
            Ok(Outcome::Refused(short, Refused::DoesNotFitAlone)) => {
                let limits = &self.admission.limits;
                let why = words::does_not_fit_alone(&name, &short, &needs, limits);
                return fails(NO_ROOM, &why);
            }
            Ok(Outcome::Refused(short, _)) => {
                return fails(NO_ROOM, &words::never_fits(&name, &short));
            }
            Ok(Outcome::NotYet(why)) => return fails(NO_ROOM, &why),
            Ok(Outcome::CardFails(why)) => {
                let why = format!("The graphics card does not answer: {why}");
                return fails(NO_ROOM, &why);
            }
            Ok(Outcome::Stopped) => {
                let signal = signals.next().map_or(libc::SIGTERM, |heard| heard.number);
                return unmeasured(Exit::Signal(signal));
            }
            Err(error) => return fails(error.exit_code(), &error),
        }

        // Not before the wait, in which other builds fill it.
        if needs.all_cores
            && let Some(disk) = disk::usage(".")
            && disk.total - disk.used < self.disk_floor
        {
            self.give_back(&claim);
            let free = disk.total - disk.used;
            return fails(NO_ROOM, &words::disk_is_low(&name, free, self.disk_floor));
        }

        if let Some(sccache) = &self.sccache {
            self.start_sccache(sccache, signals);
        }
        tell(words::starts(&name, &needs, &from));
        let slice = &self.admission.job_slice;
        let program = Path::new(&program).file_name().unwrap_or(&program);
        let mut command = self.scopes.for_job(Scope {
            slice: &slice.file_name().unwrap_or_default().to_string_lossy(),
            unit: &unit,
            ceiling,
            program: &program.to_string_lossy(),
        });
        command
            .args(&self.gate)
            .env(CLAIM_VARIABLE, &claim)
            .env(STATE_VARIABLE, &self.admission.folder);
        let path = slice.join(unit);
        match self.start(&claim, &path, command, &job.command, signals) {
            Ok(first) => {
                let began = Instant::now();
                self.admission.make_estimates_beside();
                let end = self.follow(first, &path, needs.card.is_some(), signals);
                let lasted_ms = began.elapsed().as_millis() as u64;
                // How the job ended is known, whatever becomes of the ledger.
                let measured = end.peak.measured();
                let code = Some(end.exit.code());
                if let Err(why) = self.admission.release(&claim, code, Some(measured)) {
                    tell(format!(
                        "The end of this job is not in Host's ledger: {why}"
                    ));
                }
                let ended = end.peak.ended(lasted_ms, ceiling);
                if let Some((kind, ended)) = kind.zip(ended)
                    && let Err(why) = self.admission.has_learned(&kind, &ended)
                {
                    tell(format!("Host's estimates lack this job: {why}"));
                }
                tell(words::ended(&name, &declared, &measured));
                end
            }
            Err(NotStarted::ToldToStop(signal)) => unmeasured(Exit::Signal(signal)),
            Err(NotStarted::Failed(why)) => {
                fails(COULD_NOT_START, &format!("The job was not started: {why}"))
            }
        }
    }

    /// Starts the job's first process and opens its gate, or leaves neither
    /// process nor grant.
    fn start(
        &self,
        claim: &str,
        path: &Path,
        mut command: Command,
        job: &[OsString],
        signals: &Signals,
    ) -> Result<First, NotStarted> {
        let spawned = UnixStream::pair().and_then(|(gates, ours)| {
            ours.set_nonblocking(true)?;
            let gates = OwnedFd::from(gates);
            let fd = gates.as_raw_fd();
            command.arg(fd.to_string()).args(job);
            signals.leave_to(&mut command);
            // SAFETY: the one call is async-signal-safe.
            unsafe {
                command.pre_exec(move || match libc::fcntl(fd, libc::F_SETFD, 0) {
                    0 => Ok(()),
                    _ => Err(std::io::Error::last_os_error()),
                });
            }
            Ok((First::of(command.spawn()?)?, ours))
        });
        let (mut first, ours) = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                self.give_back(claim);
                let program = command.get_program().to_string_lossy();
                return Err(NotStarted::Failed(format!("{program}: {error}")));
            }
        };
        match self.open_gate(claim, path, &mut first, ours, signals) {
            Ok(()) => Ok(first),
            Err(why) => {
                self.clear_away(claim, path, first);
                Err(why)
            }
        }
    }

    /// Lets the job begin once its gate is there and its group holds the
    /// grant. The gate's socket closes as this returns: after an error no job
    /// can begin.
    fn open_gate(
        &self,
        claim: &str,
        path: &Path,
        first: &mut First,
        mut gate: UnixStream,
        signals: &Signals,
    ) -> Result<(), NotStarted> {
        let last = Instant::now() + self.appears_within;
        let group = self.admission.cgroups.join(path);
        let is_told_to_stop = || match signals.next() {
            Some(heard) => Err(NotStarted::ToldToStop(heard.number)),
            None => Ok(()),
        };
        let mut is_there = false;
        loop {
            let mut said = [0];
            is_there |= gate.read(&mut said).is_ok() && said == [READY];
            if is_there && cgroup::processes(&group).contains(&first.child.id()) {
                break;
            }
            let ended = first.ended();
            // First: what ended it can be what this process heard too.
            is_told_to_stop()?;
            if let Some(status) = ended {
                return Err(NotStarted::Failed(format!(
                    "its scope or its gate in it was not made ({status})"
                )));
            }
            if Instant::now() >= last {
                return Err(NotStarted::Failed(format!(
                    "its scope and its gate did not appear within {:?}",
                    self.appears_within
                )));
            }
            sleep(&[signals.as_fd(), first.process.as_fd()], SOON);
        }
        let confirmed = self.admission.confirm(claim, path);
        is_told_to_stop()?;
        confirmed.map_err(|error| NotStarted::Failed(error.to_string()))?;
        gate.write_all(&[OPEN])
            .map_err(|error| NotStarted::Failed(format!("its gate has gone: {error}")))
    }

    /// Ends a first process whose gate never opened, and its claim.
    fn clear_away(&self, claim: &str, path: &Path, mut first: First) {
        // It has not been waited for, or this does nothing.
        let _ = first.child.kill();
        let _ = first.child.wait();
        let (root, group) = (&self.admission.cgroups, self.admission.cgroups.join(path));
        let last = Instant::now() + self.appears_within;
        while identity::populated(root, &group) != Standing::Over {
            if Instant::now() >= last {
                // Whatever is in it, its room is not free. It may be
                // confirmed already.
                let kept = self.admission.confirm(claim, path);
                (self.admission.tell)(&format!(
                    "The scope {} is not empty and keeps its room ({kept:?})",
                    path.display()
                ));
                return;
            }
            sleep(&[], SOON);
        }
        self.give_back(claim);
    }

    /// Ends the claim of a job that never began, whether or not its grant
    /// was confirmed: after a failed write that is not known.
    fn give_back(&self, claim: &str) {
        let given = self.admission.give_up(claim);
        if let Err(why) = given.or_else(|_| self.admission.release(claim, None, None)) {
            (self.admission.tell)(&format!(
                "The room of the claim {claim} was not given back, and is once this process \
                 has ended: {why}"
            ));
        }
    }

    /// Stays with the job until nothing of it is left.
    fn follow(&self, mut first: First, path: &Path, has_card: bool, signals: &Signals) -> JobEnd {
        let group = self.admission.cgroups.join(path);
        let mut peak = Peak::default();
        let mut ended: Option<(ExitStatus, Instant)> = None;
        let mut has_told = false;
        let mut pause = self.sample_every;
        loop {
            peak.look(&group);
            if ended.is_none()
                && let Some(status) = first.ended()
            {
                ended = Some((status, Instant::now()));
                pause = SOON;
            }
            while let Some(heard) = signals.next() {
                let first = ended.is_none().then_some(&first);
                pass_on(heard, first, has_card, &group);
            }
            let Some((status, at)) = ended else {
                sleep(&[signals.as_fd(), first.process.as_fd()], pause);
                continue;
            };
            let left = match identity::populated(&self.admission.cgroups, &group) {
                Standing::Over => {
                    return JobEnd {
                        exit: Exit::of(status),
                        peak,
                    };
                }
                Standing::Holds => "it left something running".to_owned(),
                Standing::Unknown(why) => why,
            };
            if !has_told && at.elapsed() >= QUIET {
                has_told = true;
                (self.admission.tell)(&format!(
                    "The job's program has ended, and its room is kept until all of its scope \
                     {} has: {left}",
                    path.display()
                ));
            }
            sleep(&[signals.as_fd()], pause);
            pause = (pause * 2).min(self.sample_every);
        }
    }

    fn start_sccache(&self, sccache: &Sccache, signals: &Signals) {
        if sccache.is_serving() {
            return;
        }
        let mut command = self.scopes.for_daemon(&sccache.unit());
        command
            .arg(&sccache.program)
            .arg("--start-server")
            .env_remove(CLAIM_VARIABLE)
            .env_remove(STATE_VARIABLE)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        signals.leave_to(&mut command);
        let ended = command.spawn().and_then(First::of).map(|mut first| {
            // A signal ends the wait, and is there for whoever looks next.
            sleep(&[signals.as_fd(), first.process.as_fd()], SCCACHE_WITHIN);
            let ended = first.ended();
            if ended.is_none() {
                let _ = first.child.kill();
                let _ = first.child.wait();
            }
            ended
        });
        let why = match ended {
            Ok(Some(status)) if status.success() => return,
            // Another job started it meanwhile.
            _ if sccache.is_serving() => return,
            Ok(Some(status)) => status.to_string(),
            Ok(None) => "it did not end in time".into(),
            Err(error) => error.to_string(),
        };
        (self.admission.tell)(&format!(
            "sccache was not started outside the job, which goes on: {why}"
        ));
    }
}

impl First {
    pub fn of(mut child: Child) -> std::io::Result<First> {
        // SAFETY: the pid is of a child that has not been waited for.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id(), 0) };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        // SAFETY: the descriptor is a new one that nothing else has.
        let process = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        Ok(First { child, process })
    }

    pub fn ended(&mut self) -> Option<ExitStatus> {
        let ended = self.child.try_wait();
        ended.expect("only this process waits for its child")
    }
}

/// Hands on what this process was asked. While the job's `first` process
/// runs it is asked, as it was when the job was started without a starter;
/// after that, all that is left in the `group` is. Of a job that has the
/// graphics card all is asked at once, as gpu-lock did: a shell that ends
/// alone would leave its program holding the card.
fn pass_on(heard: Heard, first: Option<&First>, has_card: bool, group: &Path) {
    // Each fails only for a process that has just ended.
    match first {
        // The terminal has sent it to the job as well.
        Some(_) if is_the_jobs_too(heard) => {}
        // SAFETY: the pidfd is open.
        Some(first) if !has_card => unsafe {
            let fd = first.process.as_raw_fd();
            let info = std::ptr::null::<libc::siginfo_t>();
            libc::syscall(libc::SYS_pidfd_send_signal, fd, heard.number, info, 0);
        },
        _ => send_all(group, heard.number),
    }
    // Ctrl-Z stopped all of the job, and a stopped process acts on no signal.
    send_all(group, libc::SIGCONT);
}

/// The terminal sent it to all of its foreground: a key, or the hangup once
/// the shell that led the session is gone. The hangup of a terminal whose
/// session this process leads is sent to this process alone.
fn is_the_jobs_too(heard: Heard) -> bool {
    // SAFETY: both only read.
    let leads = || unsafe { libc::getsid(0) == libc::getpid() };
    heard.is_from_terminal
        && match heard.number {
            libc::SIGINT | libc::SIGQUIT => true,
            libc::SIGHUP => !leads(),
            _ => false,
        }
}

/// To every process in the group and in those below it.
fn send_all(group: &Path, signal: i32) {
    // One outside this pid namespace is listed as 0.
    for pid in cgroup::processes(group).into_iter().filter(|pid| *pid != 0) {
        // SAFETY: a signal to one process.
        unsafe { libc::kill(pid as i32, signal) };
    }
    // One that goes meanwhile has nothing left in it.
    for below in std::fs::read_dir(group).into_iter().flatten().flatten() {
        if below.file_type().is_ok_and(|kind| kind.is_dir()) {
            send_all(&below.path(), signal);
        }
    }
}

/// What a job inside `outer`'s asks for beyond what that has. What it did
/// not say, it shares.
fn needs_more(ask: &Ask, outer: &Grant) -> Option<String> {
    let declared = &ask.asker.declared;
    let has = &outer.needs;
    let card = match (declared.gpu, has.card) {
        (Some(GpuNeed::Whole), Some(CardNeed::Memory(_))) => true,
        (Some(GpuNeed::Memory(needs)), Some(CardNeed::Memory(has))) => needs > has,
        (_, None) => ask.needs.card.is_some(),
        _ => false,
    };
    let of_windows = ask.asker.declared_of_windows();
    let what = [
        (declared.wsl_memory > Some(has.hold), "memory"),
        (declared.wsl_ceiling > Some(has.ceiling), "memory at most"),
        (
            of_windows > Some(has.windows) || has.windows == 0 && ask.needs.windows > 0,
            "Windows memory",
        ),
        (card, "of the graphics card"),
    ];
    let (_, what) = what.into_iter().find(|(is_more, _)| *is_more)?;
    Some(format!(
        "This job needs more {what} than the job it runs in has. Trying again will not help: ask \
         for all of it with the outer job"
    ))
}

impl Error {
    /// What a starter ends with when it could not ask.
    pub(super) fn exit_code(&self) -> i32 {
        match self {
            Error::NoLedger(_)
            | Error::Unreadable { .. }
            | Error::Broken { .. }
            | Error::OtherVersion { .. } => LEDGER_UNREADABLE,
            Error::NotToHave(_) => NO_ROOM,
            Error::NotEmpty(_) | Error::InUse(_) | Error::Claim(_) | Error::Failed(_) => {
                COULD_NOT_START
            }
        }
    }
}

impl Peak {
    fn look(&mut self, group: &Path) {
        let text = |file: &str| std::fs::read_to_string(group.join(file)).unwrap_or_default();
        let number = |file: &str| text(file).trim().parse::<u64>().ok();
        let stat = text("memory.stat");
        self.held = self.held.max(cgroup::held_in(&stat));
        let mapped = cgroup::keyed(&stat, "file_mapped");
        self.beside = self.beside.max(sum(number("memory.swap.current"), mapped));
        self.touched = self.touched.max(number("memory.peak"));
        let events = text("memory.events");
        let has_been = |key| cgroup::keyed(&events, key).is_some_and(|times| times > 0);
        self.hit_ceiling |= has_been("max");
        self.was_killed_for_memory |= has_been("oom_kill");
    }

    /// As the record keeps it.
    pub fn measured(&self) -> JobMeasured {
        JobMeasured {
            held: self.held,
            touched: self.touched,
            swap_and_mapped: self.beside,
            hit_ceiling: self.hit_ceiling,
            killed_for_memory: self.was_killed_for_memory,
        }
    }

    /// The job as an estimate counts it, none where nothing was read of it.
    pub(super) fn ended(&self, lasted_ms: u64, ceiling: u64) -> Option<Ended> {
        let most_held = sum(self.held, self.beside.filter(|_| self.held.is_some()));
        Some(Ended {
            lasted_ms,
            most_held: most_held.or(self.touched)?,
            most_kept: self.held.or(self.touched)?,
            memory_peak: self.touched.or(most_held)?,
            ceiling,
            hit_ceiling: self.hit_ceiling,
            was_killed_for_memory: self.was_killed_for_memory,
        })
    }
}

/// Of what was read; none where neither was.
pub(super) fn sum(one: Option<u64>, other: Option<u64>) -> Option<u64> {
    match (one, other) {
        (None, None) => None,
        _ => Some(one.unwrap_or(0) + other.unwrap_or(0)),
    }
}

impl Exit {
    fn of(status: ExitStatus) -> Exit {
        match (status.code(), status.signal()) {
            (Some(code), _) => Exit::Code(code),
            (None, signal) => Exit::Signal(signal.unwrap_or(libc::SIGKILL)),
        }
    }

    /// As a shell tells it.
    pub fn code(self) -> i32 {
        match self {
            Exit::Code(code) => code,
            Exit::Signal(signal) => 128 + signal,
        }
    }

    /// Ends this process the same way.
    pub fn leave(self) -> ! {
        match self {
            Exit::Code(code) => std::process::exit(code),
            Exit::Signal(signal) => die_of(signal),
        }
    }
}

/// The group this process is in, below the cgroup root.
pub fn own_group(proc: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(proc.join(format!("{}/cgroup", std::process::id()))).ok()?;
    let path = text.lines().find_map(|line| line.strip_prefix("0::/"))?;
    Some(path.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_knows_its_group() {
        let proc = ahjo_testkit::fresh_dir("own-group");
        let own = proc.join(std::process::id().to_string());
        std::fs::create_dir(&own).unwrap();
        let file = own.join("cgroup");
        std::fs::write(&file, "1:name=x:/other\n0::/jobs.slice/host-a.scope\n").unwrap();
        assert_eq!(own_group(&proc), Some("jobs.slice/host-a.scope".into()));
        std::fs::remove_dir_all(proc).unwrap();
    }
}
