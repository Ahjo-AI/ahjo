//! Reads the machine for one request, anew at each look: Windows, the
//! graphics card, the pool and then WSL, whose free memory changes fastest.
//! Each may be silent by itself.
//!
//! Windows and the card are asked through programs, which are given their
//! time and then ended. One that does not even end then is not started a
//! second time beside itself.

use std::ffi::OsString;
use std::fs::{OpenOptions, TryLockError};
use std::io::{self, PipeReader, Read as _};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use super::starter::First;
use super::{
    Admission, AskWindows, Asks, Card, Ledger, Pool, Readings, Reads, Standing, Taken, Windows,
    clock_ms, identity, signals,
};
use crate::meter::{cgroup, machine};

/// In KiB, as Windows gives them.
const WINDOWS_ARGS: [&str; 4] = [
    "-NoProfile",
    "-NonInteractive",
    "-Command",
    "$o = Get-CimInstance Win32_OperatingSystem; \
     '{0} {1}' -f $o.TotalVisibleMemorySize, $o.FreePhysicalMemory",
];
/// In MiB.
const CARD_ARGS: [&str; 2] = [
    "--query-gpu=memory.total,memory.free",
    "--format=csv,noheader,nounits",
];

/// So many errors of one program in a row, over [`Programs::fails_after`] or
/// longer, are not waited out.
const ERRORS: u32 = 5;

/// How long an ended program may take to be gone.
const GONE_WITHIN: Duration = Duration::from_millis(200);

/// Of what a program says no more is read: all it is asked for is a line.
const MOST_SAID: u64 = 64 << 10;

/// The slice and its jobs are read one after the other, and the kernel's
/// figures lag a little, so what is over may be no one's. It would still keep
/// out a job that needs exactly what is left.
const NOT_TOLD_APART: u64 = 64 << 20;

/// The command that gives the file cache back has it as its input, locked:
/// the lock lasts as long as the command, whoever started it.
const HANDING_BACK: &str = "hand-back.lock";

/// What the machine is asked through. None where it has no such thing.
#[derive(Clone, Debug)]
pub struct Programs {
    /// `powershell.exe`.
    pub windows: Option<Program>,
    /// `nvidia-smi`.
    pub card: Option<Program>,
    /// For how long a program fails before its errors are the answer.
    pub fails_after: Duration,
    /// How long an answer from Windows is recent: less than
    /// [`super::Ages`] lets it be used for.
    pub windows_recent_for: Duration,
    /// The command that has WSL give its file cache back to Windows. It is
    /// started once for a request that waits for Windows' memory, unless it
    /// runs already, and the request looks on meanwhile.
    pub hand_back: Vec<OsString>,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub path: PathBuf,
    /// Where it is started; none for this process's own folder.
    pub folder: Option<PathBuf>,
    /// How long it may take.
    pub within: Duration,
}

/// The machine, for one request ([`Admission::wait`]).
pub struct Reader<'a> {
    admission: &'a Admission,
    windows: Option<Asking>,
    card: Option<Asking>,
    windows_errors: Errors,
    recent_windows: Option<Taken<Windows>>,
    windows_recent_for: Duration,
    has_told_not_read: bool,
    card_errors: Errors,
    hand_back: Vec<OsString>,
    handing_back: Option<Child>,
    /// Something to read on it ends a reading early.
    stop: Option<BorrowedFd<'a>>,
}

impl Program {
    /// All it printed, however it ended; none when it did not in its time.
    pub(super) fn says(&self, args: &[&str], stop: BorrowedFd) -> Option<String> {
        let mut asking = Asking {
            program: self.clone(),
            left: None,
        };
        let ended = asking.run(args, Some(stop)).ok()?;
        Some(ended.said)
    }
}

/// How a program ended, and what it printed.
struct Ended {
    status: ExitStatus,
    said: String,
    errors: String,
}

struct Asking {
    program: Program,
    /// One that did not end when it was ended.
    left: Option<First>,
}

enum NoAnswer {
    /// Not in its time, or the machine could not start it now.
    Silent,
    Failed(String),
    /// There is no such program that can be started.
    NotThere(String),
}

/// The errors of one program in a row.
struct Errors {
    /// When the first was, and how many.
    row: Option<(u64, u32)>,
    fails_after: Duration,
}

impl Errors {
    /// Whether it has now failed so often and so long that it is not waited
    /// for.
    fn one_more(&mut self) -> bool {
        let now = clock_ms();
        let (since, times) = self.row.unwrap_or((now, 0));
        self.row = Some((since, times + 1));
        let lasted = Duration::from_millis(now.saturating_sub(since));
        times + 1 >= ERRORS && lasted >= self.fails_after
    }
}

impl<'a> Reader<'a> {
    pub fn new(
        admission: &'a Admission,
        programs: Programs,
        stop: Option<BorrowedFd<'a>>,
    ) -> Reader<'a> {
        let asking = |program| Asking {
            program,
            left: None,
        };
        let errors = || Errors {
            row: None,
            fails_after: programs.fails_after,
        };
        Reader {
            admission,
            windows_errors: errors(),
            recent_windows: None,
            windows_recent_for: programs.windows_recent_for,
            has_told_not_read: false,
            card_errors: errors(),
            windows: programs.windows.map(asking),
            card: programs.card.map(asking),
            hand_back: programs.hand_back,
            handing_back: None,
            stop,
        }
    }

    fn windows(&mut self) -> Option<Windows> {
        let Some(windows) = &mut self.windows else {
            return Some(Windows::Absent);
        };
        let answer = windows.ask(&WINDOWS_ARGS, self.stop);
        let answer = answer.and_then(|text| {
            let kib = numbers(&text, char::is_whitespace);
            match kib[..] {
                [total, available] if available <= total => Ok(Windows::Memory {
                    total: total << 10,
                    available: available << 10,
                }),
                _ => Err(NoAnswer::Failed("it does not read as expected".into())),
            }
        });
        let why = match answer {
            Ok(windows) => {
                self.windows_errors.row = None;
                return Some(windows);
            }
            Err(NoAnswer::Silent) => return None,
            // Once is no sign that there is none: its floor holds.
            Err(NoAnswer::Failed(_)) if !self.windows_errors.one_more() => return None,
            Err(NoAnswer::Failed(why) | NoAnswer::NotThere(why)) => why,
        };
        if !self.has_told_not_read {
            self.has_told_not_read = true;
            (self.admission.tell)(&format!(
                "Windows' memory was not read, so its floor is not kept: {why}"
            ));
        }
        Some(Windows::Absent)
    }

    /// The card, or why it is not to be waited for.
    fn card(&mut self) -> Result<Option<Card>, String> {
        let headroom = self.admission.limits.card_headroom;
        let answer = match &mut self.card {
            Some(card) => card.ask(&CARD_ARGS, self.stop),
            None => Err(NoAnswer::NotThere("there is no program to ask it".into())),
        };
        let answer = answer.and_then(|text| {
            let lines: Vec<&str> = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .collect();
            let mib = match lines[..] {
                [line] => numbers(line, |c| c == ','),
                _ => vec![],
            };
            match mib[..] {
                [total, free] if free <= total && total << 20 > headroom => Ok(Card {
                    total: total << 20,
                    free: free << 20,
                }),
                _ => Err(NoAnswer::Failed(format!(
                    "it does not tell of one card: {}",
                    text.trim()
                ))),
            }
        });
        match answer {
            Ok(card) => {
                self.card_errors.row = None;
                Ok(Some(card))
            }
            Err(NoAnswer::Silent) => Ok(None),
            Err(NoAnswer::Failed(why) | NoAnswer::NotThere(why)) => {
                match self.card_errors.one_more() {
                    true => Err(why),
                    false => Ok(None),
                }
            }
        }
    }

    fn pool(&self, ledger: &Ledger) -> Option<Pool> {
        let root = &self.admission.cgroups;
        let slice = root.join(&self.admission.job_slice);
        let mut pool = Pool::default();
        let mut own = 0;
        for grant in &ledger.granted {
            if let Some(group) = &grant.group {
                let stat = cgroup::stat(&root.join(&group.path));
                let stat = stat.as_deref();
                own += stat.and_then(cgroup::own_in).unwrap_or(0);
                let held = stat.and_then(cgroup::held_in);
                pool.held.insert(grant.claim.clone(), held);
            }
        }
        match identity::populated(root, &slice) {
            Standing::Unknown(_) => return None,
            Standing::Over => {}
            Standing::Holds => {
                // Read after the groups: what they took meanwhile counts here
                // too, where the other way round it would count nowhere.
                // The kernel's own part of it is left out: most of that is
                // what it keeps of ended jobs, which is nobody's.
                let other = cgroup::own_in(&cgroup::stat(&slice)?)?.saturating_sub(own);
                if other > NOT_TOLD_APART {
                    pool.other = other;
                }
            }
        }
        Some(pool)
    }

    fn wsl_available(&self) -> Option<u64> {
        let text = std::fs::read_to_string(self.admission.proc.join("meminfo")).ok()?;
        Some(machine::meminfo(&text).ok()?.available)
    }

    fn tell_if_not_handed_back(&mut self) {
        let Some(handing_back) = &mut self.handing_back else {
            return;
        };
        let why = match handing_back.try_wait() {
            Ok(None) => return,
            Ok(Some(status)) if status.success() => None,
            Ok(Some(status)) => Some(status.to_string()),
            Err(error) => Some(error.to_string()),
        };
        self.handing_back = None;
        if let Some(why) = why {
            self.tell_not_handed_back(&why);
        }
    }

    fn tell_not_handed_back(&self, why: &dyn std::fmt::Display) {
        (self.admission.tell)(&format!("WSL's file cache was not given back: {why}"));
    }
}

impl Reads for Reader<'_> {
    fn read(&mut self, ledger: &Ledger, asks: Asks) -> Readings {
        self.tell_if_not_handed_back();
        let at = clock_ms();
        let recent_for = self.windows_recent_for.as_millis() as u64;
        let recent = self.recent_windows.filter(|recent| {
            let age = at.checked_sub(recent.at);
            age.is_some_and(|age| age < recent_for)
        });
        let (windows, windows_asked) = match asks.windows {
            AskWindows::No => (None, AskWindows::No),
            AskWindows::UnlessRecent if recent.is_some() => (recent, AskWindows::UnlessRecent),
            AskWindows::UnlessRecent | AskWindows::Anew => {
                self.recent_windows = self.windows().map(|value| Taken { at, value });
                (self.recent_windows, AskWindows::Anew)
            }
        };
        let at = clock_ms();
        let card = match asks.card {
            true => self.card(),
            false => Ok(None),
        };
        let (card, card_fails) = match card {
            Ok(card) => (card.map(|value| Taken { at, value }), None),
            Err(why) => (None, Some(why)),
        };
        let at = clock_ms();
        let pool = self.pool(ledger).map(|value| Taken { at, value });
        let at = clock_ms();
        let wsl_available = self.wsl_available().map(|value| Taken { at, value });
        Readings {
            windows,
            windows_asked,
            card,
            card_fails,
            pool,
            wsl_available,
        }
    }

    fn windows_is_short(&mut self) {
        let Some((program, args)) = self.hand_back.split_first() else {
            return;
        };
        let mut open = OpenOptions::new();
        let open = open.read(true).write(true).create(true).mode(0o600);
        let started = open
            .open(self.admission.folder.join(HANDING_BACK))
            .and_then(|lock| {
                match lock.try_lock() {
                    Ok(()) => {}
                    Err(TryLockError::WouldBlock) => return Ok(None),
                    Err(TryLockError::Error(error)) => return Err(error),
                }
                let mut command = Command::new(program);
                command
                    .args(args)
                    .stdin(lock)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .process_group(0);
                command.spawn().map(Some)
            });
        match started {
            Ok(child) => self.handing_back = child,
            Err(error) => self.tell_not_handed_back(&error),
        }
    }
}

impl Asking {
    fn name(&self) -> String {
        let name = self.program.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    /// What the program says, asked with `args`.
    fn ask(&mut self, args: &[&str], stop: Option<BorrowedFd>) -> Result<String, NoAnswer> {
        let Ended {
            status,
            said,
            errors,
        } = self.run(args, stop)?;
        if status.success() {
            return Ok(said);
        }
        let name = self.name();
        let why = errors + &said;
        let why = why.lines().map(str::trim).find(|line| !line.is_empty());
        Err(NoAnswer::Failed(match why {
            Some(why) => format!("{name}: {status}: {why}"),
            None => format!("{name}: {status}"),
        }))
    }

    fn run(&mut self, args: &[&str], stop: Option<BorrowedFd>) -> Result<Ended, NoAnswer> {
        if let Some(left) = &mut self.left {
            if left.ended().is_none() {
                return Err(NoAnswer::Silent);
            }
            self.left = None;
        }
        let (mut first, mut out, mut errors) = match self.start(args) {
            Ok(started) => started,
            Err(error) => {
                return Err(match error.raw_os_error() {
                    Some(libc::EAGAIN | libc::ENOMEM | libc::EMFILE | libc::ENFILE) => {
                        NoAnswer::Silent
                    }
                    _ => NoAnswer::NotThere(format!("{}: {error}", self.name())),
                });
            }
        };
        let is_in_time = ends_within(&first, self.program.within, stop);
        // Its own group: what it started ends with it, however it ended.
        // SAFETY: it has not been waited for, so the group is its own.
        unsafe { libc::kill(-(first.child.id() as i32), libc::SIGKILL) };
        if !is_in_time {
            ends_within(&first, GONE_WITHIN, None);
        }
        let Some(status) = first.ended() else {
            self.left = Some(first);
            return Err(NoAnswer::Silent);
        };
        if !is_in_time {
            return Err(NoAnswer::Silent);
        }
        Ok(Ended {
            status,
            said: said(&mut out),
            errors: said(&mut errors),
        })
    }

    fn start(&self, args: &[&str]) -> io::Result<(First, PipeReader, PipeReader)> {
        let (out, to_out) = io::pipe()?;
        let (errors, to_errors) = io::pipe()?;
        for pipe in [&out, &errors] {
            // What left its group may have the other end open after it ended.
            // SAFETY: the descriptor is open.
            if unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let mut command = Command::new(&self.program.path);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(to_out)
            .stderr(to_errors)
            .process_group(0);
        if let Some(folder) = &self.program.folder {
            command.current_dir(folder);
        }
        Ok((First::of(command.spawn()?)?, out, errors))
    }
}

/// Whether `first` ended in that time and before `stop` was heard. It is not
/// waited for here.
fn ends_within(first: &First, within: Duration, stop: Option<BorrowedFd>) -> bool {
    let last = Instant::now() + within;
    let process = first.process.as_fd();
    loop {
        if is_heard(process) {
            return true;
        }
        let left = last.saturating_duration_since(Instant::now());
        if left.is_zero() || stop.is_some_and(is_heard) {
            return false;
        }
        match stop {
            Some(stop) => signals::sleep(&[process, stop], left),
            None => signals::sleep(&[process], left),
        }
    }
}

/// There is something to read on it, or a process it stands for has ended.
fn is_heard(on: BorrowedFd) -> bool {
    let mut on = libc::pollfd {
        fd: on.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one descriptor, open for the call.
    unsafe { libc::poll(&mut on, 1, 0) > 0 }
}

/// What is in the pipe now, up to [`MOST_SAID`].
fn said(pipe: &mut PipeReader) -> String {
    let mut bytes = Vec::new();
    // It ends with an error where another still has the pipe open.
    let _ = pipe.take(MOST_SAID).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The numbers `text` is made of; none unless all of it is numbers.
fn numbers(text: &str, between: impl Fn(char) -> bool) -> Vec<u64> {
    let words = text.split(between).map(str::trim);
    let words = words.filter(|word| !word.is_empty());
    let all: Result<Vec<u64>, _> = words.map(str::parse).collect();
    all.unwrap_or_default()
}
