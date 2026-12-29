//! The ledger's file and its lock, and the claims' lines.

use std::ffi::CString;
use std::fs::{DirBuilder, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, ErrorKind, Read as _, Seek, SeekFrom, Write};
use std::marker::PhantomData;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use ahjo_host_contract::claims::ClaimLine;
use ahjo_node_kit::whole_file;
use serde::{Deserialize, Serialize};

use super::Error;
use super::ledger::{LEDGER_VERSION, Ledger};

pub(super) const LEDGER: &str = "ledger.json";
const LOCK: &str = "ledger.lock";
/// A transaction takes some milliseconds, so whoever has the lock this long
/// is stopped or stuck.
const HELD_LONG: Duration = Duration::from_secs(10);
const LOOK_EVERY: Duration = Duration::from_millis(5);

/// The ledger's lock, held until this is dropped. It is on a file of its
/// own, never replaced, since the ledger's own file is replaced at each
/// write. A process that is killed lets go of it.
///
/// A process that is stopped would not, so Ctrl-Z waits until the lock is
/// let go. That is for this thread alone: a process with others must keep
/// the stopping signals from them, or one of them stops it here.
pub(super) struct Lock {
    file: File,
    _stops: StopsHeldOff,
}

impl Lock {
    /// Waits for it however long that is, and `tell`s once who has it when
    /// that is long.
    pub fn take(folder: &Path, tell: fn(&str)) -> Result<Lock, Error> {
        let path = folder.join(LOCK);
        let open = OpenOptions::new().read(true).write(true).open(&path);
        let file = open.map_err(|error| match error.kind() {
            ErrorKind::NotFound => Error::NoLedger(path.clone()),
            _ => Error::Failed(format!("{}: {error}", path.display())),
        })?;
        Lock::on(file, &path, HELD_LONG, tell)
    }

    /// The lock of a ledger about to be made.
    pub fn make(folder: &Path, tell: fn(&str)) -> Result<Lock, Error> {
        let path = folder.join(LOCK);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .map_err(|error| Error::Failed(format!("{}: {error}", folder.display())))?;
        let open = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path);
        let file = open.map_err(|error| Error::Failed(format!("{}: {error}", path.display())))?;
        Lock::on(file, &path, HELD_LONG, tell)
    }

    fn on(file: File, path: &Path, long: Duration, tell: impl Fn(&str)) -> Result<Lock, Error> {
        let stops = StopsHeldOff::now();
        let since = Instant::now();
        let mut is_held = true;
        while is_held && since.elapsed() < long {
            match file.try_lock() {
                Ok(()) => {
                    return Ok(Lock {
                        file,
                        _stops: stops,
                    });
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(LOOK_EVERY),
                // The wait below says what is wrong.
                Err(TryLockError::Error(_)) => is_held = false,
            }
        }
        if is_held {
            tell(&format!(
                "The lock on Host's ledger ({}) could not be had for {} s. {} has it now. No job \
                 is given room until it lets go: a process that is stopped goes on with kill -CONT",
                path.display(),
                long.as_secs(),
                holder(&file)
            ));
        }
        loop {
            match file.lock() {
                Ok(()) => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(Error::Failed(format!("{}: {error}", path.display()))),
            }
        }
        Ok(Lock {
            file,
            _stops: stops,
        })
    }
}

impl Drop for Lock {
    /// Closing the file is not enough: a child that another thread has just
    /// forked has it open too. The signals come through after this.
    fn drop(&mut self) {
        // It fails for no lock that was taken; closing is then what is left.
        let _ = self.file.unlock();
    }
}

/// Who has the lock, for whoever is to look at it.
fn holder(lock: &File) -> String {
    let find = || {
        let inode = lock.metadata().ok()?.ino().to_string();
        let locks = std::fs::read_to_string("/proc/locks").ok()?;
        // `1: FLOCK  ADVISORY  WRITE 1234 08:20:5678 0 EOF`, and with `->`
        // before FLOCK whoever waits for it. The device of some file systems
        // is another there than of the file.
        let pids = locks.lines().filter_map(|line| {
            let words: Vec<&str> = line.split_ascii_whitespace().collect();
            let is_it = words.get(1) == Some(&"FLOCK")
                && words.get(5)?.rsplit(':').next() == Some(inode.as_str());
            is_it.then(|| words[4])
        });
        let mut pids: Vec<&str> = pids.collect();
        pids.dedup();
        match pids[..] {
            [] => None,
            [pid] => {
                let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                Some(Some(format!("Process {pid} ({})", name.trim())))
            }
            // One is of another file with this number on another device.
            _ => Some(None),
        }
    };
    // The kernel hands the list out in pieces: a line is skipped or repeated
    // when other locks come and go meanwhile. So a repeated one counts once,
    // and it looks again when there is none (ahjo-gpnl.1).
    (0..20)
        .find_map(|_| find())
        .flatten()
        .unwrap_or_else(|| "A process that cannot be told".into())
}

/// The signals that stop a process, held off from this thread until this is
/// dropped, and then taken.
struct StopsHeldOff {
    before: libc::sigset_t,
    /// It restores the mask of the thread it was made on.
    _this_thread: PhantomData<*const ()>,
}

impl StopsHeldOff {
    fn now() -> StopsHeldOff {
        // SAFETY: both sets are set up by the calls that are given them.
        unsafe {
            let mut stops: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut stops);
            for signal in [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU] {
                libc::sigaddset(&mut stops, signal);
            }
            let mut before: libc::sigset_t = std::mem::zeroed();
            libc::pthread_sigmask(libc::SIG_BLOCK, &stops, &mut before);
            StopsHeldOff {
                before,
                _this_thread: PhantomData,
            }
        }
    }
}

impl Drop for StopsHeldOff {
    fn drop(&mut self) {
        // SAFETY: `before` is the mask this thread had.
        unsafe {
            libc::pthread_sigmask(libc::SIG_SETMASK, &self.before, std::ptr::null_mut());
        }
    }
}

/// The ledger as it is on disk. It is replaced whole, so this needs no lock.
pub(crate) fn read(folder: &Path) -> Result<Ledger, Error> {
    #[derive(Deserialize)]
    struct Versioned {
        version: u32,
    }
    let file = folder.join(LEDGER);
    let bytes = std::fs::read(&file).map_err(|error| match error.kind() {
        ErrorKind::NotFound => Error::NoLedger(file.clone()),
        _ => Error::Unreadable {
            file: file.clone(),
            why: error.to_string(),
        },
    })?;
    let version = match serde_json::from_slice(&bytes) {
        Ok(Versioned { version }) => version,
        Err(error) => match first_version(&bytes) {
            Some(version) if version != LEDGER_VERSION => version,
            _ => return Err(broken(&file, error)),
        },
    };
    if version != LEDGER_VERSION {
        return Err(Error::OtherVersion { file, version });
    }
    let ledger: Ledger = serde_json::from_slice(&bytes).map_err(|error| broken(&file, error))?;
    match ledger.impossible() {
        Some(why) => Err(broken(&file, why)),
        None => Ok(ledger),
    }
}

/// The version a ledger cut short begins with, where all of it is there.
fn first_version(bytes: &[u8]) -> Option<u32> {
    let rest = bytes.strip_prefix(b"{\"version\":")?;
    let end = rest.iter().position(|byte| !byte.is_ascii_digit())?;
    std::str::from_utf8(&rest[..end]).ok()?.parse().ok()
}

fn broken(file: &Path, why: impl std::fmt::Display) -> Error {
    Error::Broken {
        file: file.to_owned(),
        why: why.to_string(),
    }
}

/// Puts `ledger` in place, on the disk when this returns. The caller holds
/// the lock. After an error it may be there or not.
pub(super) fn write(folder: &Path, ledger: &Ledger) -> Result<(), Error> {
    if let Some(why) = ledger.impossible() {
        return Err(Error::Failed(format!("not written, since {why}")));
    }
    write_beside(folder, LEDGER, ledger)
}

/// Puts `value` in place as the ledger's `file` or one beside it, on the disk
/// when this returns. The caller holds the lock.
pub(super) fn write_beside(folder: &Path, file: &str, value: &impl Serialize) -> Result<(), Error> {
    let file = folder.join(file);
    let write = || -> io::Result<()> {
        remove_leftovers(folder)?;
        let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
        whole_file::replace(&file, Some(Permissions::from_mode(0o600)), |out| {
            out.write_all(&bytes)
        })?;
        File::open(folder)?.sync_all()
    };
    write().map_err(|error| Error::Failed(format!("{}: {error}", file.display())))
}

/// Gives the ledger's file a second name beside it, on the disk when this
/// returns: the file stays there when the ledger is replaced. The caller holds
/// the lock. Done again for the same file, it finds the name it gave.
pub(super) fn keep(folder: &Path) -> Result<PathBuf, Error> {
    let file = folder.join(LEDGER);
    let keep = || -> io::Result<PathBuf> {
        let kept = std::fs::symlink_metadata(&file)?;
        if !kept.is_file() {
            return Err(io::Error::other("it is not a file"));
        }
        let since = kept.modified()?.duration_since(UNIX_EPOCH);
        let written_at = since.unwrap_or_default().as_millis();
        let mut name = folder.join(format!("ledger.broken-{written_at}.json"));
        let mut others = 0;
        while let Err(error) = std::fs::hard_link(&file, &name) {
            if error.kind() != ErrorKind::AlreadyExists {
                return Err(error);
            }
            if std::fs::symlink_metadata(&name)?.ino() == kept.ino() {
                break;
            }
            others += 1;
            name = folder.join(format!("ledger.broken-{written_at}-{others}.json"));
        }
        File::open(folder)?.sync_all()?;
        Ok(name)
    };
    keep().map_err(|error| Error::Failed(format!("{} is not kept: {error}", file.display())))
}

/// Moves `file` to a name beside it that says when it was closed, on the disk
/// when this returns; none when it is not there. The caller holds the lock.
pub(super) fn put_aside(folder: &Path, file: &str, at: u64) -> Result<Option<PathBuf>, Error> {
    let (from, (stem, kind)) = (
        folder.join(file),
        file.split_once('.').unwrap_or((file, "")),
    );
    let put = || -> io::Result<Option<PathBuf>> {
        let aside = folder.join(format!("{stem}.closed-{at}.{kind}"));
        match rename_to_new(&from, &aside) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        File::open(folder)?.sync_all()?;
        Ok(Some(aside))
    };
    put().map_err(|error| Error::Failed(format!("{}: {error}", from.display())))
}

/// Renames in one step, and fails where there is a file of that name, so
/// nothing is lost to it.
fn rename_to_new(from: &Path, to: &Path) -> io::Result<()> {
    let name = |path: &Path| CString::new(path.as_os_str().as_bytes());
    let (from, to) = (name(from)?, name(to)?);
    let here = libc::AT_FDCWD;
    let flags = libc::RENAME_NOREPLACE;
    // SAFETY: both names end with a zero and live through the call.
    match unsafe { libc::renameat2(here, from.as_ptr(), here, to.as_ptr(), flags) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Puts `text` in place as `file`, which is not there yet, on the disk when
/// this returns. The caller holds the lock.
pub(super) fn put_new(folder: &Path, file: &str, text: &[u8]) -> Result<(), Error> {
    let file = folder.join(file);
    let put = || -> io::Result<()> {
        whole_file::replace(&file, Some(Permissions::from_mode(0o600)), |out| {
            out.write_all(text)
        })?;
        File::open(folder)?.sync_all()
    };
    put().map_err(|error| Error::Failed(format!("{}: {error}", file.display())))
}

/// Removes what a process killed while it wrote left beside the ledger: with
/// the lock held, nobody else writes in the folder.
fn remove_leftovers(folder: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(b".ahjo-save-")
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

pub(super) fn exists(folder: &Path, file: &str) -> Result<Option<PathBuf>, Error> {
    let file = folder.join(file);
    match std::fs::symlink_metadata(&file) {
        Ok(_) => Ok(Some(file)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Failed(format!("{}: {error}", file.display()))),
    }
}

/// Adds `lines` to the record, on the disk when this returns. After an error
/// some may be there: all are to be written again, and readers drop the
/// second.
pub(super) fn append(record: &Path, lines: &[ClaimLine]) -> io::Result<()> {
    // Never waits on a pipe, never follows a link out of the folder.
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(record)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    for line in lines {
        let mut bytes = Vec::new();
        // A line cut short by a full disk must not swallow this one. Another
        // tool's line seen half way looks the same, and then an empty line
        // is left, which readers skip.
        if file.seek(SeekFrom::End(0))? > 0 {
            file.seek(SeekFrom::End(-1))?;
            let mut last = [0];
            file.read_exact(&mut last)?;
            if last != *b"\n" {
                bytes.push(b'\n');
            }
        }
        serde_json::to_writer(&mut bytes, line)?;
        bytes.push(b'\n');
        // One write, which heavy's and gpu-lock's, who take no lock, cannot
        // split.
        let written = file.write(&bytes)?;
        if written != bytes.len() {
            return Err(io::Error::other(format!(
                "it took {written} of {} bytes",
                bytes.len()
            )));
        }
    }
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_the_locks_file_in_a_forked_child_does_not_keep_it() {
        let folder = ahjo_testkit::fresh_dir("admission-lock");
        let lock = Lock::make(&folder, |_| {}).unwrap();
        // What a fork gives the child: another descriptor of the same open
        // file.
        let _childs = lock.file.try_clone().unwrap();
        let other = File::open(folder.join(LOCK)).unwrap();
        assert!(other.try_lock().is_err());
        drop(lock);
        other.try_lock().unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn who_holds_the_lock_long_is_told_and_waited_for() {
        let folder = ahjo_testkit::fresh_dir("admission-lock-held");
        let path = folder.join(LOCK);
        let lock = Lock::make(&folder, |_| {}).unwrap();
        let (tells, told) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| {
                let file = File::open(&path).unwrap();
                let tell = |why: &str| tells.send(why.to_owned()).unwrap();
                Lock::on(file, &path, Duration::from_millis(20), tell).map(drop)
            });
            let why = told.recv().unwrap();
            let this = format!("Process {} (", std::process::id());
            assert!(why.contains(&this), "{why}");
            assert!(!waits.is_finished());
            drop(lock);
            waits.join().unwrap().unwrap();
        });
        assert!(told.try_recv().is_err(), "it is told once");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
