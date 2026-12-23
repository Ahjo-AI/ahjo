//! The signals a starter acts on itself, read one by one instead of
//! interrupting it.

use std::fs::File;
use std::io::{self, Read as _};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};
use std::time::Duration;

/// Each would end this process.
const FOR_THE_JOB: [i32; 6] = [
    libc::SIGTERM,
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGUSR1,
    libc::SIGUSR2,
];
const STOPS: [i32; 3] = [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU];

/// The signals that are the job's once there is one, for this process to read,
/// and those that stop it (Ctrl-Z), kept off it.
pub struct Signals {
    /// A signalfd.
    heard: File,
    /// The mask the process came with, which its job is given.
    before: libc::sigset_t,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Heard {
    pub number: i32,
    /// The kernel sent it, to every process in the terminal's foreground.
    pub is_from_terminal: bool,
}

/// The descriptor of the process's [`Signals`]; below zero before them.
static HEARD: AtomicI32 = AtomicI32::new(-1);
static HAS_TAKEN_ONE: AtomicBool = AtomicBool::new(false);

/// Waits until `to` can be written to without waiting, for as long as no
/// signal has come: a reader that is slow loses nothing, and one that never
/// reads does not keep this process from what it was asked.
pub(super) fn can_write(to: BorrowedFd) -> bool {
    let watched = |fd, events| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let mut fds = [
        watched(to.as_raw_fd(), libc::POLLOUT),
        // One below zero is passed over.
        watched(HEARD.load(Relaxed), libc::POLLIN),
    ];
    let most = match HAS_TAKEN_ONE.load(Relaxed) {
        true => 0,
        false => -1,
    };
    loop {
        // SAFETY: `fds` is an array of the two, open for the call.
        let polled = unsafe { libc::poll(fds.as_mut_ptr(), 2, most) };
        if polled >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return fds[0].revents != 0;
        }
    }
}

impl Signals {
    /// An error when the process has another thread already: those begun later
    /// keep the signals off too, and one that did not would take them.
    pub fn take() -> io::Result<Signals> {
        let threads = std::fs::read_dir("/proc/self/task")?.count();
        if threads != 1 {
            return Err(io::Error::other(format!(
                "A starter takes its signals while its process does one thing at a time, or they \
                 would end it: this one does {threads}"
            )));
        }
        // SAFETY: each set is set up by the call that is first given it, and
        // the descriptor is a new one that nothing else has.
        unsafe {
            // Ignored, it would have the kernel forget how the job ended.
            libc::signal(libc::SIGCHLD, libc::SIG_DFL);
            let mut asked = set(&[]);
            for signal in FOR_THE_JOB {
                // One the caller had ignored (nohup) stays ignored.
                let mut now: libc::sigaction = std::mem::zeroed();
                libc::sigaction(signal, std::ptr::null(), &mut now);
                if now.sa_sigaction != libc::SIG_IGN {
                    libc::sigaddset(&mut asked, signal);
                }
            }
            let mut before = set(&[]);
            libc::pthread_sigmask(libc::SIG_BLOCK, &asked, &mut before);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set(&STOPS), std::ptr::null_mut());
            let heard = libc::signalfd(-1, &asked, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
            if heard < 0 {
                return Err(io::Error::last_os_error());
            }
            HEARD.store(heard, Relaxed);
            Ok(Signals {
                heard: File::from_raw_fd(heard),
                before,
            })
        }
    }

    /// What was heard and not yet taken.
    pub(super) fn next(&self) -> Option<Heard> {
        let mut bytes = [0; size_of::<libc::signalfd_siginfo>()];
        let read = (&self.heard).read(&mut bytes).ok()?;
        if read < bytes.len() {
            return None;
        }
        HAS_TAKEN_ONE.store(true, Relaxed);
        // SAFETY: the kernel wrote one of these; any bytes are one.
        let info: libc::signalfd_siginfo =
            unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) };
        Some(Heard {
            number: info.ssi_signo as i32,
            is_from_terminal: info.ssi_code > 0,
        })
    }

    /// While `wait` runs, Ctrl-Z stops this process as it does any other.
    pub(super) fn stoppable<T>(&self, wait: impl FnOnce() -> T) -> T {
        // SAFETY: both sets are set up.
        unsafe {
            let mut were = set(&[]);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &set(&STOPS), &mut were);
            let waited = wait();
            libc::pthread_sigmask(libc::SIG_SETMASK, &were, std::ptr::null_mut());
            waited
        }
    }

    /// `command` is to run with the signals as this process was given them.
    pub(super) fn leave_to(&self, command: &mut Command) {
        let before = self.before;
        // SAFETY: the one call is async-signal-safe.
        unsafe {
            command.pre_exec(move || {
                libc::sigprocmask(libc::SIG_SETMASK, &before, std::ptr::null_mut());
                Ok(())
            });
        }
    }
}

impl AsFd for Signals {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.heard.as_fd()
    }
}

/// Ends this process by `signal`, as one that was never told to handle it.
pub(super) fn die_of(signal: i32) -> ! {
    // SAFETY: only this process's own settings change.
    unsafe {
        // The job has left its core already, if it was to.
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        libc::signal(signal, libc::SIG_DFL);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set(&[signal]), std::ptr::null_mut());
        libc::raise(signal);
    }
    // One that ends no process.
    std::process::exit(128 + signal)
}

/// Sleeps until one of `watched` has something to say, or for `most`.
pub(super) fn sleep(watched: &[BorrowedFd], most: Duration) {
    let mut fds: Vec<libc::pollfd> = watched
        .iter()
        .map(|fd| libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    let most = most.as_millis().clamp(1, i32::MAX as u128) as i32;
    // It may end early: whoever calls it looks for itself.
    // SAFETY: `fds` is an array of that many, open for the call.
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, most) };
}

fn set(signals: &[i32]) -> libc::sigset_t {
    // SAFETY: the set is set up by the first call.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in signals {
            libc::sigaddset(&mut set, *signal);
        }
        set
    }
}
