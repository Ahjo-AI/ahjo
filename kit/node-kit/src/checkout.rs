//! Which folder of a project a Git worktree's stands for.

use std::path::{Path, PathBuf};

/// Where `folder` would be in the main checkout of the Git worktree it is
/// in; `None` outside a worktree. A worktree's `.git` is a file naming its
/// folder in the main checkout's (`gitdir: /srv/ahjo/.git/worktrees/x`).
pub fn in_main(folder: &Path) -> Option<PathBuf> {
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
    let main = shared.parent()?;
    let main = match main.canonicalize() {
        Ok(real) if cfg!(unix) => real,
        Ok(_) => main.to_path_buf(),
        Err(_) => return None,
    };
    Some(main.join(folder.strip_prefix(top).ok()?))
}
