//! Which of the node's stored files or folders kept its relays or agents
//! from opening. The system's error does not say, so it is looked for once
//! the start has failed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::Error;

/// What the start reads or makes, in the node's folder.
const FOLDERS: [&str; 8] = [
    "agents",
    "relays",
    "agents/archive",
    "relays/relays",
    "relays/layout",
    "relays/comments",
    "relays/notes",
    "relays/runs",
];

/// What to say of `error`: which file or folder of `node_dir` it is about and
/// what is wrong with it. An error with words of its own names it already.
pub(crate) fn said(node_dir: &Path, error: &Error) -> String {
    if error.code == "upgrade_failed" || !error.message.contains("(os error ") {
        return ahjo_core::plain(&error.message);
    }
    let mut files = Vec::new();
    for name in FOLDERS {
        let folder = node_dir.join(name);
        if fs::symlink_metadata(&folder).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        {
            continue;
        }
        if fs::metadata(&folder).is_ok_and(|found| !found.is_dir()) {
            return format!("`{name}` in the node's folder is not a folder");
        }
        match fs::read_dir(&folder) {
            Ok(entries) => files.extend(entries.flatten().map(|entry| entry.path())),
            Err(why) => return unread(name, &why),
        }
    }
    // Only one that fails as the start did is what the start failed on.
    let failed = files.iter().find_map(|file| {
        let why = opened(file).err()?;
        (why.to_string() == error.message).then_some((file, why))
    });
    match failed {
        Some((file, why)) => {
            let name = file.strip_prefix(node_dir).unwrap_or(file);
            unread(&name.display().to_string(), &why)
        }
        None => format!(
            "something in `agents` or `relays` in the node's folder could not be read or \
             written ({})",
            ahjo_core::plain(&error.message)
        ),
    }
}

/// Whether `error` is of a kind that passes by itself: too many open files, a
/// read or write the device failed, a full disk, a resource that is busy, or a
/// time-out. A text that holds several of the system's errors passes only
/// when each does.
pub(crate) fn passes(error: &Error) -> bool {
    let mut numbers = (error.message.split("(os error ").skip(1))
        .filter_map(|rest| rest.split_once(')')?.0.parse::<i32>().ok())
        .peekable();
    if numbers.peek().is_none() {
        return error.code == "timed_out";
    }
    numbers.all(number_passes)
}

fn number_passes(number: i32) -> bool {
    use io::ErrorKind::{StorageFull, TimedOut, WouldBlock};
    // These have no kind of their own.
    #[cfg(unix)]
    if [libc::EMFILE, libc::ENFILE, libc::EIO].contains(&number) {
        return true;
    }
    let kind = io::Error::from_raw_os_error(number).kind();
    matches!(kind, StorageFull | TimedOut | WouldBlock)
}

fn unread(name: &str, why: &io::Error) -> String {
    let kind = why.kind();
    format!("`{name}` in the node's folder could not be opened ({kind})")
}

/// Opening a named pipe would wait for its writer.
fn opened(file: &PathBuf) -> io::Result<()> {
    if fs::metadata(file)?.is_file() {
        fs::File::open(file)?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Only a failure that may be over a moment later is worth another try,
    /// also when another error's words hold it (ahjo-e5q1).
    #[test]
    fn an_error_that_passes_is_told_from_one_that_stays() {
        let of = |number| crate::error::io(io::Error::from_raw_os_error(number));
        for number in [
            libc::EMFILE,
            libc::ENFILE,
            libc::EIO,
            libc::ENOSPC,
            libc::EAGAIN,
            libc::ETIMEDOUT,
        ] {
            assert!(passes(&of(number)), "{number}");
        }
        for number in [libc::EACCES, libc::ENOENT, libc::ENOTDIR, libc::EROFS] {
            assert!(!passes(&of(number)), "{number}");
        }
        let failed = |message: String| Error::new("upgrade_failed", message);
        let (full, denied) = (of(libc::ENOSPC).message, of(libc::EACCES).message);
        assert!(passes(&failed(format!("moving a to b stopped: {full}"))));
        assert!(!passes(&failed(format!("{full}; then {denied}"))));
        assert!(!passes(&failed("both a and b exist".into())));
        assert!(passes(&Error::new("timed_out", "no answer")));
        assert!(!passes(&Error::new("invalid_data", "torn")));
    }

    /// A file is named only when it fails as the start did; else the words
    /// say it is not known which, without the system's number.
    #[test]
    fn what_failed_is_named_or_said_not_to_be_known() {
        let node = std::env::temp_dir().join(format!("ahjo-unopened-{}", std::process::id()));
        let _ = fs::remove_dir_all(&node);
        fs::create_dir_all(node.join("relays/runs")).unwrap();
        let full = Error::new("io", "No space left on device (os error 28)");
        let said_of = |error: &Error| said(&node, error);
        assert_eq!(
            said_of(&full),
            "something in `agents` or `relays` in the node's folder could not be read or written \
             (No space left on device)"
        );
        let gone = node.join("relays/runs/run_a.ndjson");
        std::os::unix::fs::symlink(node.join("nowhere"), &gone).unwrap();
        assert!(said_of(&full).starts_with("something in"));
        let missing = crate::error::io(io::Error::from_raw_os_error(2));
        assert_eq!(
            said_of(&missing),
            "`relays/runs/run_a.ndjson` in the node's folder could not be opened (entity not found)"
        );
        fs::remove_dir_all(&node).unwrap();
    }
}
