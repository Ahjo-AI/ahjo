//! Puts a file in place whole or not at all: written under a new name beside
//! it, then renamed over it. A write that fails leaves the old file as it was
//! and nothing beside it.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes `file` anew. With `permissions` (those of the file replaced), no one
/// they keep out can open the new one at any moment, and a disk that does not
/// take them refuses the write; without, it gets what any new file gets.
pub fn replace(
    file: &Path,
    permissions: Option<Permissions>,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    replace_by(File::set_permissions, file, permissions, write)
}

fn replace_by(
    set: impl FnOnce(&File, Permissions) -> Result<()>,
    file: &Path,
    permissions: Option<Permissions>,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    let (temporary, mut out) = beside(file, permissions.is_some())?;
    let result = permissions
        .map_or(Ok(()), |permissions| set(&out, permissions))
        .and_then(|()| write(&mut out))
        // On the disk before the name is: a power cut leaves the old or the new.
        .and_then(|()| out.sync_all());
    drop(out);
    let result = result.and_then(|()| std::fs::rename(&temporary, file));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// A new, empty file beside `file`, never one that is there or what a link
/// of that name leads to. A `private` one is for its owner alone; Windows
/// gives it what its folder gives any file.
pub fn beside(file: &Path, private: bool) -> Result<(PathBuf, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let folder = file
        .parent()
        .ok_or_else(|| Error::other("file has no parent"))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    loop {
        let temporary = folder.join(format!(
            ".ahjo-save-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match options.open(&temporary) {
            Ok(out) => return Ok((temporary, out)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_write_that_fails_leaves_the_old_file_and_nothing_beside_it() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.txt");
        std::fs::write(&file, "original").unwrap();
        let permissions = std::fs::metadata(&file).unwrap().permissions();
        let result = replace(&file, Some(permissions), |out| {
            out.write_all(b"partial")?;
            Err(Error::other("write failed"))
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn permissions_that_cannot_be_set_refuse_the_write() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.json");
        std::fs::write(&file, "original").unwrap();
        let permissions = std::fs::metadata(&file).unwrap().permissions();
        let refuse = |_: &File, _| Err(Error::other("not here"));
        let result = replace_by(refuse, &file, Some(permissions), |_| {
            panic!("written before it was private")
        });
        assert_eq!(result.unwrap_err().to_string(), "not here");
        assert_eq!(std::fs::read(&file).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_is_private_before_anything_is_in_it() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.json");
        let mode = |file: &File| file.metadata().unwrap().permissions().mode() & 0o777;
        std::fs::write(&file, "old").unwrap();
        for kept in [0o600, 0o640, 0o755] {
            std::fs::set_permissions(&file, Permissions::from_mode(kept)).unwrap();
            let permissions = std::fs::metadata(&file).unwrap().permissions();
            replace(&file, Some(permissions), |out| {
                assert_eq!((mode(out), out.metadata()?.len()), (kept, 0));
                out.write_all(b"new")
            })
            .unwrap();
            assert_eq!(mode(&File::open(&file).unwrap()), kept);
        }
        // Before its permissions are set, too.
        let (_, out) = beside(&file, true).unwrap();
        assert_eq!(mode(&out), 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_at_the_temporary_name_is_not_written_through() {
        let folder = tempfile::tempdir().unwrap();
        let other = folder.path().join("other");
        std::fs::write(&other, "another's").unwrap();
        let (first, _) = beside(&other, false).unwrap();
        let name = first.file_name().unwrap().to_string_lossy().into_owned();
        let (stem, number) = name.rsplit_once('-').unwrap();
        let number: u64 = number.parse().unwrap();
        for n in number + 1..number + 50 {
            let at = folder.path().join(format!("{stem}-{n}"));
            // Another test may have taken the name already.
            let _ = std::os::unix::fs::symlink(&other, at);
        }
        let file = folder.path().join("a.txt");
        replace(&file, None, |out| out.write_all(b"new")).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(std::fs::read(&other).unwrap(), b"another's");
        assert!(!file.symlink_metadata().unwrap().is_symlink());
    }
}
