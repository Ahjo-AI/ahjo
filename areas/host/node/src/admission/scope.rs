//! The scope a job runs in, and the gate it waits behind there.

use std::ffi::OsString;
use std::fs::File;
use std::io::{ErrorKind, Read as _};
use std::os::fd::FromRawFd;
use std::os::unix::process::CommandExt;
use std::process::Command;

/// The scope a job is to run in.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    pub slice: &'a str,
    pub unit: &'a str,
    /// The most memory its processes may have, in bytes.
    pub ceiling: u64,
    /// The program's name alone: the journal keeps a unit's description for
    /// months, and arguments can carry private text.
    pub program: &'a str,
}

/// Starts scopes. Each command, given a program and its arguments, puts its
/// own process in a new scope and then becomes that program, with the same
/// pid, descriptors, environment and signals.
pub trait Scopes {
    fn for_job(&self, scope: Scope) -> Command;
    /// For what is to outlive the jobs: outside their slice and its limits.
    fn for_daemon(&self, unit: &str) -> Command;
}

/// The user's systemd.
#[derive(Clone, Debug)]
pub struct SystemdRun {
    /// The most swap a job may have, in bytes.
    pub swap: u64,
}

impl SystemdRun {
    fn scope(unit: &str) -> Command {
        let mut command = Command::new("systemd-run");
        command
            .args(["--user", "--scope", "--quiet", "--collect"])
            // The program's arguments are its own, a `$` in them too.
            .arg("--expand-environment=no")
            .arg(format!("--unit={unit}"));
        command
    }
}

impl Scopes for SystemdRun {
    fn for_job(&self, scope: Scope) -> Command {
        let mut command = SystemdRun::scope(scope.unit);
        command
            .arg(format!("--slice={}", scope.slice))
            .arg(format!("--property=MemoryMax={}", scope.ceiling))
            .arg(format!("--property=MemorySwapMax={}", self.swap))
            .arg("--property=OOMPolicy=kill")
            .arg(format!("--description=Host job: {}", scope.program))
            .arg("--");
        command
    }

    fn for_daemon(&self, unit: &str) -> Command {
        let mut command = SystemdRun::scope(unit);
        command.arg("--");
        command
    }
}

/// Not begun: its scope or its gate failed.
pub(super) const COULD_NOT_START: i32 = 125;
/// What the starter writes to let the job begin.
pub(super) const OPEN: u8 = b'1';

/// What the gate's process does: `args` are the descriptor of the pipe it
/// waits on, and then the job's command, which it becomes once the starter
/// says so. It returns only when no job began, with the exit code to end
/// with. A pipe that ends without a word is a starter that died or changed
/// its mind.
pub fn gate(mut args: impl Iterator<Item = OsString>) -> i32 {
    let pipe = args.next().and_then(|fd| fd.to_str()?.parse().ok());
    let Some(pipe) = pipe.filter(|fd| *fd > 2) else {
        return COULD_NOT_START;
    };
    // SAFETY: the starter left it open for this alone.
    let mut pipe = unsafe { File::from_raw_fd(pipe) };
    let mut said = [0];
    match pipe.read_exact(&mut said) {
        Ok(()) if said == [OPEN] => {}
        _ => return COULD_NOT_START,
    }
    drop(pipe);
    let Some(program) = args.next() else {
        return COULD_NOT_START;
    };
    become_it(Command::new(program).args(args))
}

/// Returns only when it could not, with the exit code a shell gives.
pub(super) fn become_it(command: &mut Command) -> i32 {
    let error = command.exec();
    let program = command.get_program().to_string_lossy();
    eprintln!("{program}: {error}");
    match error.kind() {
        ErrorKind::NotFound => 127,
        _ => 126,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_is_told_the_limits_and_the_programs_name() {
        let command = SystemdRun { swap: 2 << 30 }.for_job(Scope {
            slice: "jobs.slice",
            unit: "host-a.scope",
            ceiling: 4 << 30,
            program: "cargo",
        });
        let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(command.get_program(), "systemd-run");
        assert_eq!(
            args,
            [
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "--expand-environment=no",
                "--unit=host-a.scope",
                "--slice=jobs.slice",
                "--property=MemoryMax=4294967296",
                "--property=MemorySwapMax=2147483648",
                "--property=OOMPolicy=kill",
                "--description=Host job: cargo",
                "--",
            ]
        );
    }
}
