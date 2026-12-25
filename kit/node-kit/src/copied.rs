//! Which folders a folder stands for. One that holds copies of another says
//! so in a file, its mark, so a session working in a copy is known for the
//! folder it is about: a relay run's step works in a copy of the run's
//! folder, which must stay private where that folder is (ahjo-fhkc).

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use crate::checkout;

/// The file's name. What clears a holder leaves it while a copy is there.
pub const MARK: &str = ".ahjo-copies-of";

/// More folders than any chain of copies has: marks that lead round in a ring
/// would name ever deeper ones.
const MOST: usize = 64;

/// Says that each folder directly in `holder` is a copy of `source`. The mark
/// names all that `source` stands for now ([`origins`]), so it still does
/// once a copy or a worktree between is gone. Said once; a holder that
/// already says so is left as it is.
pub fn mark(holder: &Path, source: &Path) -> io::Result<()> {
    let mark = holder.join(MARK);
    if mark.try_exists()? {
        return Ok(());
    }
    let named: Vec<_> = (origins(source)?.into_iter())
        .map(|path| path.into_os_string().into_encoded_bytes())
        .collect();
    let next = holder.join(format!("{MARK}.next"));
    std::fs::write(&next, named.join(&0))?;
    std::fs::rename(next, mark)
}

/// Every folder `folder` stands for, itself first and then nearest first:
/// where it is in each folder a [`mark`] around it says it is in a copy of,
/// and in its Git worktree's main checkout, and what those stand for in turn.
/// The copy's `docs` is the original's `docs`. A folder closed to the node is
/// where its path says. An error says no path, and means that `folder` stands
/// for one that is not known: a mark does not read, or a main checkout is
/// gone.
pub fn origins(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = vec![folder.to_path_buf()];
    let mut next = 0;
    while let Some(folder) = found.get(next).cloned() {
        for origin in marked(&folder)?
            .into_iter()
            .chain(checkout::find_in_main(&folder)?)
        {
            if !found.contains(&origin) {
                found.push(origin);
            }
        }
        if found.len() > MOST {
            return Err(io::Error::other("a copy's marks name too many folders"));
        }
        next += 1;
    }
    Ok(found)
}

/// Where `folder` is in the folders that the marks around it name.
fn marked(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for holder in folder.ancestors() {
        let mark = holder.join(MARK);
        let named = match std::fs::read(&mark) {
            Ok(named) => named,
            Err(error) if is_absent(&error) => continue,
            // The folder itself may be closed, not a mark in it.
            Err(error)
                if error.kind() == ErrorKind::PermissionDenied
                    && mark.symlink_metadata().is_err_and(|error| {
                        is_absent(&error) || error.kind() == ErrorKind::PermissionDenied
                    }) =>
            {
                continue;
            }
            Err(error) => {
                let why = format!("a copy's mark does not read: {error}");
                return Err(io::Error::new(error.kind(), why));
            }
        };
        let within = folder.strip_prefix(holder).unwrap_or(Path::new(""));
        for original in named.split(|byte| *byte == 0) {
            let mut original = path(original);
            if !original.is_absolute() {
                return Err(io::Error::other("a copy's mark names no folder"));
            }
            original.extend(within.components().skip(1));
            found.push(original);
        }
    }
    Ok(found)
}

fn is_absent(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

#[cfg(unix)]
fn path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(bytes).into()
}
#[cfg(not(unix))]
fn path(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        root.canonicalize().unwrap()
    }

    fn make(path: PathBuf) -> PathBuf {
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// A mark names the copy it was made from and the first folder, also
    /// once the copy between them is cleared away.
    #[test]
    fn a_copy_of_a_copy_stands_for_both() {
        let root = root("ahjo-copied-twice");
        let (first, second) = (make(root.join("first")), make(root.join("second")));
        mark(&first, Path::new("/public")).unwrap();
        mark(&second, &first.join("work/docs")).unwrap();
        std::fs::remove_dir_all(&first).unwrap();
        let notes = second.join("work/notes");
        assert_eq!(
            origins(&notes).unwrap(),
            [
                notes,
                first.join("work/docs/notes"),
                "/public/docs/notes".into()
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A mark may name a folder that turns out to be in a copy itself.
    #[test]
    fn a_mark_that_names_a_copy_is_followed_on() {
        let root = root("ahjo-copied-late");
        let (first, second) = (make(root.join("first")), make(root.join("second")));
        mark(&second, &first.join("work")).unwrap();
        mark(&first, Path::new("/private")).unwrap();
        let found = origins(&second.join("work")).unwrap();
        assert_eq!(found.last().unwrap(), Path::new("/private"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A folder closed to the node, as another user's home is, has no mark
    /// it knows of, nor has a copy of one behind it; a closed mark is there.
    #[test]
    fn only_a_closed_mark_is_an_error_and_not_a_closed_folder() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid reads this process's user and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("skipped: root reads everything");
            return;
        }
        let root = root("ahjo-copied-closed");
        let set = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let (home, copy) = (make(root.join("home")), make(root.join("copy")));
        let app = make(home.join("app"));
        make(app.join(".git/worktrees/fix"));
        let worktree = make(root.join("wt"));
        let named = "gitdir: ../home/app/.git/worktrees/fix\n";
        std::fs::write(worktree.join(".git"), named).unwrap();
        set(&home, 0o000);
        mark(&copy, &app).unwrap();
        let work = copy.join("work");
        let found = [&app, &work, &worktree].map(|folder| origins(folder));
        set(&home, 0o700);
        let [of_app, of_work, of_worktree] = found.map(Result::unwrap);
        assert_eq!(of_app, std::slice::from_ref(&app));
        assert_eq!(of_work, [work.clone(), app.clone()]);
        assert_eq!(of_worktree, [worktree, app.clone()]);

        // A file where a folder was has none in it either.
        let file = root.join("file");
        std::fs::write(&file, "").unwrap();
        assert!(origins(&file.join("gone")).is_ok());

        set(&copy.join(MARK), 0o000);
        assert!(origins(&work).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A worktree whose main checkout is gone may have been a private one's.
    #[test]
    fn a_worktree_whose_main_checkout_is_gone_is_an_error() {
        let root = root("ahjo-copied-orphan");
        let (worktree, holder) = (make(root.join("wt")), make(root.join("copy")));
        let named = format!("gitdir: {}/gone/.git/worktrees/fix\n", root.display());
        std::fs::write(worktree.join(".git"), named).unwrap();
        for error in [
            origins(&worktree.join("docs")).unwrap_err(),
            mark(&holder, &worktree).unwrap_err(),
        ] {
            let error = error.to_string();
            assert!(error.contains("main checkout"), "{error}");
            assert!(!error.contains("ahjo-copied-orphan"), "{error}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// No copy is made of a copy whose own mark does not read, and why says
    /// no path. Marks in a ring end too.
    #[test]
    fn a_mark_that_does_not_read_is_an_error() {
        let root = root("ahjo-copied-unread");
        let (first, second) = (make(root.join("first")), make(root.join("second")));
        make(first.join(MARK));
        let error = mark(&second, &first.join("work")).unwrap_err().to_string();
        assert!(!error.contains("ahjo-copied-unread"), "{error}");
        assert!(!second.join(MARK).exists());

        for nothing in ["", "elsewhere"] {
            std::fs::write(second.join(MARK), nothing).unwrap();
            assert!(origins(&second.join("work")).is_err(), "{nothing:?}");
        }
        let within = second.join("work/deeper");
        std::fs::write(second.join(MARK), within.as_os_str().as_encoded_bytes()).unwrap();
        assert!(origins(&second.join("work")).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
