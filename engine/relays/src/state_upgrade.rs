//! The one move of a node's folder from the time relays were called
//! missions. `<node>/missions` becomes `<node>/relays`: its
//! `missions/<slug>.mission.toml` files (and their backups and deleted
//! copies) become `relays/<slug>.relay.toml`, and its agents move to
//! `<node>/agents`. The paths runs recorded into the old folder are
//! rewritten to where the files now are, and a run's git worktree is told
//! where it moved. The files' own fields are upgraded right after, at
//! start (`stored_upgrade`), and as they are read (`document_migrate`,
//! `ledger_migrate`).
//!
//! Then the relays' notes become comments: `relays/notes/<slug>.notes.toml`
//! (and its deleted copies) becomes `relays/comments/<slug>.comments.toml`,
//! whose fields are upgraded as it is read.
//!
//! Every step can run again after a stop part way: the old folder is
//! renamed last, so a folder still named `missions` is upgraded once more.
//! The worktrees to repair are written down before that rename and crossed
//! off once repaired, so a stop between the two still repairs them on the
//! next start. A worktree that will not repair keeps the areas that call
//! this from opening, saying what to run.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::Error;

const OLD: &str = "missions";
const OLD_SUFFIX: &str = ".mission.toml";
const NEW_SUFFIX: &str = ".relay.toml";
/// In the new folder: the worktrees still to repair, one path per line,
/// relative to the folder.
const PENDING_REPAIR: &str = "worktree-repair.pending";
const OLD_NOTES: (&str, &str) = ("notes", ".notes.toml");
const NEW_COMMENTS: (&str, &str) = ("comments", ".comments.toml");

/// Moves an older node folder's relay state into place; nothing to do when
/// there is none. Two areas call this as they start, so it runs once at a
/// time.
pub(crate) fn upgrade(node_dir: &Path) -> Result<(), Error> {
    static ONE: Mutex<()> = Mutex::new(());
    let _guard = ONE.lock().unwrap_or_else(|error| error.into_inner());
    let old = node_dir.join(OLD);
    let new = node_dir.join("relays");
    match fs::symlink_metadata(&old) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            repair_pending(&new)?;
            return notes_to_comments(&new);
        }
        Err(error) => return Err(crate::error::io(error)),
        Ok(_) => {}
    }
    if fs::symlink_metadata(&new).is_ok() {
        return Err(Error::new(
            "upgrade_failed",
            format!(
                "both {} and {} exist; move what you keep in the first into the second and remove it",
                old.display(),
                new.display()
            ),
        ));
    }
    move_folder(node_dir, &old, &new).map_err(|error| {
        Error::new(
            "upgrade_failed",
            format!(
                "moving {} to {}: {error}; settle that and start the node again, which carries on where this stopped",
                old.display(),
                new.display()
            ),
        )
    })?;
    repair_pending(&new)?;
    notes_to_comments(&new)
}

/// Moves `notes/` to `comments/`, each `<slug>.notes.toml` (and its deleted
/// copies) renamed `<slug>.comments.toml`. The files are renamed first and
/// the folder merged last, so a stop part way carries on at the next start.
fn notes_to_comments(relays: &Path) -> Result<(), Error> {
    let old = relays.join(OLD_NOTES.0);
    let new = relays.join(NEW_COMMENTS.0);
    let moved = || -> io::Result<()> {
        if !fs::symlink_metadata(&old)?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is not a folder", old.display()),
            ));
        }
        for entry in fs::read_dir(&old)? {
            let name = entry?.file_name();
            let Some(name) = name.to_str() else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "{} in {} is not a UTF-8 name; rename or remove it",
                        name.to_string_lossy(),
                        old.display()
                    ),
                ));
            };
            if name.contains(OLD_NOTES.1) {
                let to = old.join(name.replacen(OLD_NOTES.1, NEW_COMMENTS.1, 1));
                refuse_existing(&to)?;
                fs::rename(old.join(name), to)?;
            }
        }
        merge(&old, &new)
    };
    match fs::symlink_metadata(&old) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(crate::error::io(error)),
        Ok(_) => moved().map_err(|error| {
            Error::new(
                "upgrade_failed",
                format!(
                    "moving {} to {}: {error}; settle that and start the node again, which carries on where this stopped",
                    old.display(),
                    new.display()
                ),
            )
        }),
    }
}

fn move_folder(node_dir: &Path, old: &Path, new: &Path) -> io::Result<()> {
    let agents = old.join("agents");
    if fs::symlink_metadata(&agents).is_ok() {
        merge(&agents, &node_dir.join("agents"))?;
    }
    let documents = old.join(OLD);
    let renamed = old.join("relays");
    if fs::symlink_metadata(&documents).is_ok() {
        fs::rename(&documents, &renamed)?;
    }
    if renamed.is_dir() {
        for entry in fs::read_dir(&renamed)? {
            let name = entry?.file_name();
            let Some(name) = name.to_str() else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "{} in {} is not a UTF-8 name; rename or remove it",
                        name.to_string_lossy(),
                        renamed.display()
                    ),
                ));
            };
            if name.contains(OLD_SUFFIX) {
                let to = renamed.join(name.replacen(OLD_SUFFIX, NEW_SUFFIX, 1));
                refuse_existing(&to)?;
                fs::rename(renamed.join(name), to)?;
            }
        }
    }
    let paths = Paths::new(node_dir, old, new);
    for file in recorded(old)? {
        let text = fs::read_to_string(&file)?;
        let updated = paths.rewrite(&text);
        if updated != text {
            crate::ledger_migrate::replace_private(&file, &updated)?;
        }
    }
    let mut pending = String::new();
    for tree in git_worktrees(old)? {
        let relative = tree.strip_prefix(old).unwrap_or(&tree);
        let Some(relative) = relative.to_str() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is not a UTF-8 path; rename it", tree.display()),
            ));
        };
        pending.push_str(relative);
        pending.push('\n');
    }
    if !pending.is_empty() {
        crate::ledger_migrate::replace_private(&old.join(PENDING_REPAIR), &pending)?;
    }
    fs::rename(old, new)?;
    #[cfg(unix)]
    fs::File::open(node_dir)?.sync_all()?;
    Ok(())
}

/// Repairs the worktrees a move left to repair, crossing each off as it
/// is done; the first that will not repair stops the start.
fn repair_pending(new: &Path) -> Result<(), Error> {
    let list = new.join(PENDING_REPAIR);
    let text = match fs::read_to_string(&list) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other.map_err(crate::error::io)?,
    };
    let mut left: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    while let Some(tree) = left.first() {
        repair_worktree(new, tree)?;
        left.remove(0);
        let rest: String = left.iter().map(|line| format!("{line}\n")).collect();
        if rest.is_empty() {
            fs::remove_file(&list).map_err(crate::error::io)?;
        } else {
            crate::ledger_migrate::replace_private(&list, &rest).map_err(crate::error::io)?;
        }
    }
    Ok(())
}

/// Moves every entry of `from` into `to`, folder into folder; a file at both
/// is a collision the user settles.
fn merge(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_err() {
        return fs::rename(from, to);
    }
    if !from.is_dir() || !to.is_dir() || fs::symlink_metadata(from)?.is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} and {} are both there; keep one of the two, remove the other",
                from.display(),
                to.display()
            ),
        ));
    }
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        merge(&entry.path(), &to.join(entry.file_name()))?;
    }
    fs::remove_dir(from)
}

fn refuse_existing(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} is already there; keep one of the two, remove the other",
                path.display()
            ),
        )),
    }
}

/// Where the old folder's paths now are.
struct Paths {
    agents: (String, String),
    documents: (String, String),
    rest: (String, String),
}

impl Paths {
    fn new(node_dir: &Path, old: &Path, new: &Path) -> Self {
        let slash = |path: PathBuf| format!("{}/", path.display());
        Self {
            agents: (slash(old.join("agents")), slash(node_dir.join("agents"))),
            documents: (slash(old.join(OLD)), slash(new.join("relays"))),
            rest: (slash(old.to_path_buf()), slash(new.to_path_buf())),
        }
    }

    /// The text with each path into the old folder pointing where its file
    /// now is; a relay file's name ends in `.relay.toml`.
    fn rewrite(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find(&self.rest.0) {
            out.push_str(&rest[..at]);
            let path = &rest[at..];
            let (from, to) = [&self.agents, &self.documents]
                .into_iter()
                .find(|(from, _)| path.starts_with(from.as_str()))
                .unwrap_or(&self.rest);
            out.push_str(to);
            rest = &path[from.len()..];
            if from == &self.documents.0 {
                let end = rest
                    .find(|c: char| c == '/' || c == '"' || c == '\'' || c.is_whitespace())
                    .unwrap_or(rest.len());
                let name = &rest[..end];
                if name.contains(OLD_SUFFIX) {
                    out.push_str(&name.replacen(OLD_SUFFIX, NEW_SUFFIX, 1));
                    rest = &rest[end..];
                }
            }
        }
        out.push_str(rest);
        out
    }
}

/// The files that record paths: each run's ledger and frozen bindings, and
/// each seat's record.
fn recorded(old: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in read_dir(&old.join("runs"))? {
        let name = entry.file_name().unwrap_or_default().to_string_lossy();
        if name.ends_with(".ndjson") || name.ends_with(".bindings.toml") {
            files.push(entry);
        }
    }
    for seat in read_dir(&old.join("seats"))? {
        let record = seat.join("dispatch.json");
        if record.is_file() {
            files.push(record);
        }
    }
    Ok(files)
}

fn read_dir(dir: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
        Ok(entries) => entries.map(|entry| entry.map(|e| e.path())).collect(),
    }
}

/// The git worktrees runs made inside the old folder: each holds a `.git`
/// file naming its repository, which names the worktree back by path.
fn git_worktrees(old: &Path) -> io::Result<Vec<PathBuf>> {
    fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) -> io::Result<()> {
        let git = dir.join(".git");
        if git.is_file() {
            found.push(dir.to_path_buf());
            return Ok(());
        }
        if depth == 0 || git.exists() {
            return Ok(());
        }
        for entry in read_dir(dir)? {
            if fs::symlink_metadata(&entry)?.is_dir() {
                walk(&entry, depth - 1, found)?;
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    for folder in ["workspaces", "worktrees"] {
        walk(&old.join(folder), 4, &mut found)?;
    }
    Ok(found)
}

/// Tells the repository where its worktree now is, `name` being the
/// worktree's path in the relays folder `relays`. Git's own words name the
/// repository, so they go to the node's log: a chat may read the refusal.
fn repair_worktree(relays: &Path, name: &str) -> Result<(), Error> {
    let tree = relays.join(name);
    let repaired = std::process::Command::new("git")
        .arg("-C")
        .arg(&tree)
        .args(["worktree", "repair"])
        .output();
    let why = match repaired {
        Ok(output) if output.status.success() => return Ok(()),
        Ok(output) => String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        Err(error) => error.to_string(),
    };
    eprintln!(
        "relays: git -C {} worktree repair failed: {why}",
        tree.display()
    );
    Err(Error::new(
        "upgrade_failed",
        format!(
            "the worktree {name} in the relays folder could not be repaired; the node's log says \
             why. Run `git worktree repair` in it, or remove its folder and run `git worktree \
             prune` in its repository, then start the node again"
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_paths_point_where_the_files_moved() {
        let node = Path::new("/n");
        let paths = Paths::new(node, &node.join("missions"), &node.join("relays"));
        let text = r#"{"snapshot":"/n/missions/runs/run_a.snapshot.toml","agent_path":"/n/missions/agents/w.toml","source":"/n/missions/missions/hello.mission.toml","text":"see /n/missions/missions/a.mission.toml.bak and /n/missionsx"}"#;
        assert_eq!(
            paths.rewrite(text),
            r#"{"snapshot":"/n/relays/runs/run_a.snapshot.toml","agent_path":"/n/agents/w.toml","source":"/n/relays/relays/hello.relay.toml","text":"see /n/relays/relays/a.relay.toml.bak and /n/missionsx"}"#
        );
    }
}
