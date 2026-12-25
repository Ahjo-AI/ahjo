//! Which folder of a project a Git worktree's stands for.

use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

/// Where `folder` would be in the main checkout of the Git worktree it is
/// in; `None` outside a worktree, or where the main checkout is gone.
pub fn in_main(folder: &Path) -> Option<PathBuf> {
    find_in_main(folder).ok().flatten()
}

/// [`in_main`], with an error where the main checkout is gone: what the
/// worktree stood for is not known then. The error says no path. A worktree's
/// `.git` is a file naming its folder in the main checkout's
/// (`gitdir: /srv/ahjo/.git/worktrees/x`).
pub fn find_in_main(folder: &Path) -> io::Result<Option<PathBuf>> {
    let Some((main, within)) = named(folder) else {
        return Ok(None);
    };
    let main = match main.canonicalize() {
        Ok(real) if cfg!(unix) => real,
        Ok(_) => main,
        // A folder closed to the node is where its path says.
        Err(error) if error.kind() == ErrorKind::PermissionDenied => main,
        Err(error) => {
            return Err(io::Error::new(
                error.kind(),
                format!("the main checkout of its Git worktree is not there: {error}"),
            ));
        }
    };
    Ok(Some(main.join(within)))
}

/// The main checkout that the worktree around `folder` names, and where
/// `folder` is in it.
fn named(folder: &Path) -> Option<(PathBuf, &Path)> {
    let (top, git) = folder.ancestors().find_map(|dir| {
        let git = dir.join(".git");
        git.exists().then_some((dir, git))
    })?;
    if !git.is_file() {
        return None;
    }
    let said = std::fs::read_to_string(&git).ok()?;
    let own = top.join(said.strip_prefix("gitdir:")?.trim());
    let worktrees = own.parent()?;
    let shared = worktrees.parent()?;
    if worktrees.file_name()? != "worktrees" || shared.file_name()? != ".git" {
        return None;
    }
    // A relative name's `..` is taken back here: a path that is not read
    // must not seem to be below the worktree.
    let mut main = PathBuf::new();
    for part in shared.parent()?.components() {
        match part {
            Component::ParentDir => {
                main.pop();
            }
            part => main.push(part),
        }
    }
    Some((main, folder.strip_prefix(top).ok()?))
}
