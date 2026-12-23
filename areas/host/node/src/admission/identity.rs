//! Who holds a claim: a process until the job's group is known, then the
//! group. Both are known by the boot they belong to, since a pid, an inode
//! and a path are all given again.

use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::heavy::{START_SLACK, boot_time, clock_ticks, start_ticks};
use crate::meter::cgroup::keyed;

/// Whether what holds a claim is still there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    Holds,
    Over,
    /// It cannot be told, so the claim stays.
    Unknown(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Process {
    pub boot_id: String,
    pub pid: u32,
    /// Clock ticks after boot, which tell it from a later process with its
    /// pid.
    pub started: u64,
}

impl Process {
    pub(super) fn this(proc: &Path, boot: &str) -> Result<Process, String> {
        let pid = std::process::id();
        let file = proc.join(format!("{pid}/stat"));
        let stat = std::fs::read_to_string(&file)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        Ok(Process {
            boot_id: boot.to_owned(),
            pid,
            started: start_ticks(&stat)
                .ok_or_else(|| format!("{} has no start time", file.display()))?,
        })
    }

    /// The process that asked as `pid` at `asked_at` (Unix ms), if it still
    /// runs: one that started later has the pid of one that is gone. A clock
    /// that was set since can make this wrong either way, so nothing but the
    /// end of a claim without room may hang on it.
    pub(super) fn that_asked(proc: &Path, boot: &str, pid: u32, asked_at: u64) -> Option<Process> {
        let booted = boot_time(&std::fs::read_to_string(proc.join("stat")).ok()?)?;
        let found = Process::with_pid(proc, boot, pid)?;
        let started = booted + found.started * 1000 / clock_ticks();
        (started <= asked_at + START_SLACK).then_some(found)
    }

    /// The process that has `pid` now, whoever it is. No room may hang on it.
    pub(super) fn with_pid(proc: &Path, boot: &str, pid: u32) -> Option<Process> {
        let stat = std::fs::read_to_string(proc.join(format!("{pid}/stat"))).ok()?;
        Some(Process {
            boot_id: boot.to_owned(),
            pid,
            started: start_ticks(&stat)?,
        })
    }

    /// In place of one that is gone, or that nobody can name.
    pub(super) fn gone() -> Process {
        Process {
            boot_id: String::new(),
            pid: 0,
            started: 0,
        }
    }

    pub fn standing(&self, proc: &Path, boot: &str) -> Standing {
        if self.boot_id != boot {
            return Standing::Over;
        }
        let file = proc.join(format!("{}/stat", self.pid));
        let stat = match std::fs::read_to_string(&file) {
            Ok(stat) => stat,
            // It can go between the opening and the reading.
            Err(error)
                if error.kind() == ErrorKind::NotFound
                    || error.raw_os_error() == Some(libc::ESRCH) =>
            {
                return match proc.join("self").exists() {
                    true => Standing::Over,
                    false => Standing::Unknown(format!("no process table at {}", proc.display())),
                };
            }
            Err(error) => return Standing::Unknown(format!("{}: {error}", file.display())),
        };
        let state = stat.rfind(')').and_then(|end| {
            let rest = stat[end + 1..].trim_start();
            rest.chars().next()
        });
        match (state, start_ticks(&stat)) {
            // Killed, and its parent has not asked how it ended.
            (Some('Z' | 'X'), _) => Standing::Over,
            (Some(_), Some(started)) if started == self.started => Standing::Holds,
            (Some(_), Some(_)) => Standing::Over,
            _ => Standing::Unknown(format!("{} does not read as expected", file.display())),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub boot_id: String,
    /// Below the cgroup root.
    pub path: PathBuf,
    pub inode: u64,
}

impl Group {
    /// The group now at `path`, which has a process in it.
    pub(super) fn at(root: &Path, path: &Path, boot: &str) -> Result<Group, String> {
        let is_below = path
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        if !is_below || path.as_os_str().is_empty() {
            return Err(format!("{} is no path of a group", path.display()));
        }
        let inode = std::fs::metadata(root.join(path))
            .map_err(|error| format!("{}: {error}", path.display()))?
            .ino();
        let group = Group {
            boot_id: boot.to_owned(),
            path: path.to_owned(),
            inode,
        };
        match group.standing(root, boot) {
            Standing::Holds => Ok(group),
            Standing::Over => Err(format!("{} has no process in it", path.display())),
            Standing::Unknown(why) => Err(why),
        }
    }

    pub fn standing(&self, root: &Path, boot: &str) -> Standing {
        if self.boot_id != boot {
            return Standing::Over;
        }
        let dir = root.join(&self.path);
        match std::fs::metadata(&dir) {
            Ok(found) if found.ino() != self.inode => Standing::Over,
            Ok(_) => populated(root, &dir),
            Err(error) if error.kind() == ErrorKind::NotFound => gone(root),
            Err(error) => Standing::Unknown(format!("{}: {error}", dir.display())),
        }
    }
}

/// Whether any process is in the group at `dir` or in one below it.
pub(super) fn populated(root: &Path, dir: &Path) -> Standing {
    let file = dir.join("cgroup.events");
    match std::fs::read_to_string(&file) {
        Ok(text) => match keyed(&text, "populated") {
            Some(0) => Standing::Over,
            Some(_) => Standing::Holds,
            None => Standing::Unknown(format!("{} does not say populated", file.display())),
        },
        // Removed while it was read.
        Err(error) if error.raw_os_error() == Some(libc::ENODEV) => Standing::Over,
        Err(error) if error.kind() == ErrorKind::NotFound && !dir.exists() => gone(root),
        Err(error) => Standing::Unknown(format!("{}: {error}", file.display())),
    }
}

/// A folder that is not there is a group that ended only where the tree is.
pub(super) fn gone(root: &Path) -> Standing {
    match root.join("cgroup.procs").exists() {
        true => Standing::Over,
        false => Standing::Unknown(format!("no cgroup tree at {}", root.display())),
    }
}
