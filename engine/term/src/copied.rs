//! A folder that holds copies of another says so in a file, so a session
//! working in a copy is known for the folder it is about: a relay run's step
//! works in a copy of the run's folder, which must stay private where that
//! folder is (ahjo-fhkc).

use std::io;
use std::path::{Path, PathBuf};

/// The file's name. What clears a holder leaves it while a copy is there.
pub const MARK: &str = ".ahjo-copies-of";

/// Says that each folder directly in `holder` is a copy of `original`. Said
/// once; a holder that already says so is left as it is.
pub fn mark(holder: &Path, original: &Path) -> io::Result<()> {
    let mark = holder.join(MARK);
    if mark.try_exists()? {
        return Ok(());
    }
    let next = holder.join(format!("{MARK}.next"));
    std::fs::write(&next, original.as_os_str().as_encoded_bytes())?;
    std::fs::rename(next, mark)
}

/// Where `folder` is in what it is a copy of, if a [`mark`] around it says
/// it is in one: the copy's `docs` is the original's `docs`.
pub fn original(folder: &Path) -> Option<PathBuf> {
    let (holder, original) =
        (folder.ancestors()).find_map(|dir| Some((dir, std::fs::read(dir.join(MARK)).ok()?)))?;
    let mut original = named(original);
    let within = folder.strip_prefix(holder).ok()?;
    original.extend(within.components().skip(1));
    Some(original)
}

#[cfg(unix)]
fn named(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(bytes).into()
}
#[cfg(not(unix))]
fn named(bytes: Vec<u8>) -> PathBuf {
    String::from_utf8_lossy(&bytes).into_owned().into()
}
