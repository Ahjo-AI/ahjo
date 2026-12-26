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
