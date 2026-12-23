//! What the tests with processes of their own share: waiting for something to
//! be so, and following a process system call by system call.

use std::ops::ControlFlow;
use std::path::Path;
use std::process::Child;
use std::time::{Duration, Instant};

/// Set for a process that is to be [`follow`]ed.
pub const TRACED: &str = "AHJO_ADMISSION_TRACED";

/// Several processes may write the same file at once.
pub fn write_whole(file: &Path, text: &str) {
    let beside = file.with_extension(format!("new-{}", std::process::id()));
    std::fs::write(&beside, text).unwrap();
    std::fs::rename(beside, file).unwrap();
}

#[track_caller]
pub fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let last = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(30));
    while !is_so() {
        assert!(Instant::now() < last, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

/// The process this is called in waits to be followed, when it is to be.
pub fn may_be_followed() {
    if std::env::var_os(TRACED).is_some() {
        // SAFETY: it stops until its parent follows it.
        unsafe {
            libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0);
            libc::raise(libc::SIGSTOP);
        }
    }
}

/// Follows the process this thread has just started with [`TRACED`] set,
/// calling `at` before each of its system calls from the first time it takes
/// the ledger's lock, with the thread's id and the call's number. Ends when
/// `at` breaks off, or the process is gone.
pub fn follow(child: &Child, mut at: impl FnMut(i32, i64) -> ControlFlow<()>) {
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
                    if has_begun && let ControlFlow::Break(()) = at(thread, call) {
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
