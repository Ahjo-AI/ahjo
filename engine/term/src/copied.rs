//! A folder that holds copies of another says so in a file, so a session
//! working in a copy is known for the folder it is about: a relay run's step
//! works in a copy of the run's folder, which must stay private where that
//! folder is (ahjo-fhkc).

use std::io;
use std::path::{Path, PathBuf};

/// The file's name. What clears a holder leaves it while a copy is there.
pub const MARK: &str = ".ahjo-copies-of";

/// Says that each folder directly in `holder` is a copy of `source`. Where
/// `source` is in a copy itself, the mark names the folder the first copy was
/// made of, and so still does once the copies between are gone. Said once; a
/// holder that already says so is left as it is.
pub fn mark(holder: &Path, source: &Path) -> io::Result<()> {
    let mark = holder.join(MARK);
    if mark.try_exists()? {
        return Ok(());
    }
    let next = holder.join(format!("{MARK}.next"));
    // A mark never names a folder in a copy, so one step back is the first.
    let first = original(source).unwrap_or_else(|| source.to_path_buf());
    std::fs::write(&next, first.as_os_str().as_encoded_bytes())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A run started in a step's copy copies that copy. Its copies are of
    /// the first folder, also once the copy between them is cleared away
    /// (ahjo-fhkc).
    #[test]
    fn a_copy_of_a_copy_is_of_the_first_folder() {
        let root = std::env::temp_dir().join(format!("ahjo-copied-{}", std::process::id()));
        let (first, second) = (root.join("first"), root.join("second"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        mark(&first, Path::new("/private")).unwrap();
        mark(&second, &first.join("work/docs")).unwrap();
        let of = || original(&second.join("work/notes"));
        assert_eq!(of(), Some("/private/docs/notes".into()));
        std::fs::remove_dir_all(&first).unwrap();
        assert_eq!(of(), Some("/private/docs/notes".into()));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
