//! Reads the machine for one request, anew at each look: Windows, the
//! graphics card, the pool and then WSL, whose free memory changes fastest.
//! Each may be silent by itself.
//!
//! Windows and the card are asked through programs, which are given their
//! time and then ended. One that does not even end then is not started a
//! second time beside itself.

use std::ffi::OsString;
use std::io::{self, PipeReader, Read as _};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use super::starter::First;
use super::{
    Admission, Card, Ledger, Pool, Readings, Reads, Standing, Taken, Windows, clock_ms, identity,
    signals,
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

/// So many errors of the card in a row, over [`Programs::card_fails_after`]
/// or longer, are not waited out.
const ERRORS: u32 = 5;

/// How long an ended program may take to be gone.
const GONE_WITHIN: Duration = Duration::from_millis(200);

/// What the machine is asked through. None where it has no such thing.
#[derive(Clone, Debug)]
pub struct Programs {
    /// `powershell.exe`.
    pub windows: Option<Program>,
    /// `nvidia-smi`.
    pub card: Option<Program>,
    pub card_fails_after: Duration,
    /// The command that has WSL give its file cache back to Windows. It is
    /// started once for a request that waits for Windows' memory, and the
    /// request looks on meanwhile.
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
    card_fails_after: Duration,
    hand_back: Vec<OsString>,
    handing_back: Option<Child>,
    /// When the first of the card's errors in a row was, and how many.
    card_errors: Option<(u64, u32)>,
    /// Something to read on it ends a reading early.
    stop: Option<BorrowedFd<'a>>,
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
        Reader {
            admission,
            windows: programs.windows.map(asking),
            card: programs.card.map(asking),
            card_fails_after: programs.card_fails_after,
            hand_back: programs.hand_back,
            handing_back: None,
            card_errors: None,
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
        match answer {
            Ok(windows) => Some(windows),
            Err(NoAnswer::Silent) => None,
            // Without interop the program is not found, or says so and fails.
            Err(NoAnswer::Failed(_)) => Some(Windows::Absent),
        }
    }

    /// The card, or why it is not to be waited for.
    fn card(&mut self) -> Result<Option<Card>, String> {
        let headroom = self.admission.limits.card_headroom;
        let answer = match &mut self.card {
            Some(card) => card.ask(&CARD_ARGS, self.stop),
            None => Err(NoAnswer::Failed("there is no program to ask it".into())),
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
        let why = match answer {
            Ok(card) => {
                self.card_errors = None;
                return Ok(Some(card));
            }
            Err(NoAnswer::Silent) => {
                self.card_errors = None;
                return Ok(None);
            }
            Err(NoAnswer::Failed(why)) => why,
        };
        let now = clock_ms();
        let (since, times) = self.card_errors.unwrap_or((now, 0));
        self.card_errors = Some((since, times + 1));
        let is_long = Duration::from_millis(now.saturating_sub(since)) >= self.card_fails_after;
        match times + 1 >= ERRORS && is_long {
            true => Err(why),
            false => Ok(None),
        }
    }

    fn pool(&self, ledger: &Ledger) -> Option<Pool> {
        let root = &self.admission.cgroups;
        let slice = root.join(&self.admission.job_slice);
        let mut pool = Pool::default();
        for grant in &ledger.granted {
            if let Some(group) = &grant.group {
                let held = cgroup::held(&root.join(&group.path));
                pool.held.insert(grant.claim.clone(), held);
            }
        }
        match identity::populated(root, &slice) {
            Standing::Unknown(_) => return None,
            // What the kernel keeps of ended jobs is nobody's.
            Standing::Over => {}
            Standing::Holds => {
                // Read after the groups: what they took meanwhile counts here
                // too, where the other way round it would count nowhere.
                let held = pool.held.values().flatten().sum();
                pool.other = cgroup::held(&slice)?.saturating_sub(held);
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
    fn read(&mut self, ledger: &Ledger) -> Readings {
        self.tell_if_not_handed_back();
        let at = clock_ms();
        let windows = self.windows().map(|value| Taken { at, value });
        let at = clock_ms();
        let (card, card_fails) = match self.card() {
            Ok(card) => (card.map(|value| Taken { at, value }), None),
            Err(why) => (None, Some(why)),
        };
        let at = clock_ms();
        let pool = self.pool(ledger).map(|value| Taken { at, value });
        let at = clock_ms();
        let wsl_available = self.wsl_available().map(|value| Taken { at, value });
        Readings {
            windows,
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
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        match command.spawn() {
            Ok(child) => self.handing_back = Some(child),
            Err(error) => self.tell_not_handed_back(&error),
        }
    }
}

impl Asking {
    /// What the program says, asked with `args`.
    fn ask(&mut self, args: &[&str], stop: Option<BorrowedFd>) -> Result<String, NoAnswer> {
        if let Some(left) = &mut self.left {
            if left.ended().is_none() {
                return Err(NoAnswer::Silent);
            }
            self.left = None;
        }
        let name = self.program.path.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        let (mut first, mut out, mut errors) = match self.start(args) {
            Ok(started) => started,
            Err(error) => {
                return Err(match error.raw_os_error() {
                    Some(libc::EAGAIN | libc::ENOMEM | libc::EMFILE | libc::ENFILE) => {
                        NoAnswer::Silent
                    }
                    _ => NoAnswer::Failed(format!("{name}: {error}")),
                });
            }
        };
        let Some(status) = ends_within(&mut first, self.program.within, stop) else {
            // Its own group: what it started ends with it.
            // SAFETY: it has not been waited for, so the group is its own.
            unsafe { libc::kill(-(first.child.id() as i32), libc::SIGKILL) };
            if ends_within(&mut first, GONE_WITHIN, None).is_none() {
                self.left = Some(first);
            }
            return Err(NoAnswer::Silent);
        };
        if status.success() {
            return Ok(said(&mut out));
        }
        let why = said(&mut errors) + &said(&mut out);
        let why = why.lines().map(str::trim).find(|line| !line.is_empty());
        Err(NoAnswer::Failed(match why {
            Some(why) => format!("{name}: {status}: {why}"),
            None => format!("{name}: {status}"),
        }))
    }

    fn start(&self, args: &[&str]) -> io::Result<(First, PipeReader, PipeReader)> {
        let (out, to_out) = io::pipe()?;
        let (errors, to_errors) = io::pipe()?;
        for pipe in [&out, &errors] {
            // What it started may have the other end open after it ended.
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

/// How `first` ended; none when it did not in that time, or `stop` was heard.
fn ends_within(
    first: &mut First,
    within: Duration,
    stop: Option<BorrowedFd>,
) -> Option<ExitStatus> {
    let last = Instant::now() + within;
    loop {
        if let Some(status) = first.ended() {
            return Some(status);
        }
        let left = last.saturating_duration_since(Instant::now());
        if left.is_zero() || stop.is_some_and(is_heard) {
            return None;
        }
        let process = first.process.as_fd();
        match stop {
            Some(stop) => signals::sleep(&[process, stop], left),
            None => signals::sleep(&[process], left),
        }
    }
}

fn is_heard(stop: BorrowedFd) -> bool {
    let mut stop = libc::pollfd {
        fd: stop.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one descriptor, open for the call.
    unsafe { libc::poll(&mut stop, 1, 0) > 0 }
}

/// All that is in the pipe now.
fn said(pipe: &mut PipeReader) -> String {
    let mut bytes = Vec::new();
    // It ends with an error where another still has the pipe open.
    let _ = pipe.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The numbers `text` is made of; none unless all of it is numbers.
fn numbers(text: &str, between: impl Fn(char) -> bool) -> Vec<u64> {
    let words = text.split(between).map(str::trim);
    let words = words.filter(|word| !word.is_empty());
    let all: Result<Vec<u64>, _> = words.map(str::parse).collect();
    all.unwrap_or_default()
}
