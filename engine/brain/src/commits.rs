//! The one committer of a brain. It puts pages into Git beside people and
//! programs that edit, stage and commit there at the same moment, and is
//! killed at any point without losing their work or its own.
//!
//! Git has a lock for its index and none for the pages, so a commit is made
//! of copies: the named files are copied once, the copies are checked, and
//! the same copies are committed. Then, each step on the disk before the
//! next begins:
//!
//! 1. Write `lock`, with a token of this commit's own. Journal `taking`.
//!    Link `lock` to Git's `index.lock`, which keeps other Git commands from
//!    the index.
//! 2. Refuse a file staged in another version than HEAD's or the copy's:
//!    the staged one would be lost.
//! 3. Build the tree from HEAD and the copies in an index of its own, and the
//!    commit on it. Journal `built`, with what Git's index held of each file.
//!    Pages that the brain itself writes are put in place now ([`placing`]).
//! 4. Move HEAD to the commit, if it is where it was; else again from 2.
//! 5. Put those files, and no others, into Git's index: a new one renamed over
//!    it. Before this Git shows the commit as staged backwards, and a
//!    `git commit` then would undo it, which `index.lock` prevents.
//! 6. Remove `index.lock`. Journal `done`.
//!
//! What was interrupted is settled from the journal before anything else is
//! committed ([`Turn::settle`]). It changes nothing it cannot account for:
//! then it says what it found, and nothing is committed until a person has
//! settled it.
//!
//! Git's hooks for commits do not run, as the brain checks its pages itself.

pub mod git;
mod placing;
mod queue;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::fs::{self, File, TryLockError};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

use ahjo_core::Error;
use serde::{Deserialize, Serialize};

use crate::{pages, remote};
use git::{Blob, Entries, Repo, as_settings, failed, fed, line, out, parts, sync_folder};
use placing::Operation;
pub use placing::{Cleared, Kept, Settle, Stopped, Write, hash};
use queue::Place;

/// The committer's folder, beside Git's index: one for each work tree, on
/// the index's own file system.
const FOLDER: &str = "ahjo-brain";
/// Git's hash of an empty file begins so, by either of its two algorithms.
const EMPTY: &[&str] = &["e69de29bb2d1d643", "473a0f4c3be8a936"];

/// How often what is waited for is looked at.
const LOOK: Duration = Duration::from_millis(20);

/// The right to commit to one work tree, until dropped. What an earlier
/// commit left is settled once this is held.
pub struct Turn {
    repo: Repo,
    dir: PathBuf,
    /// Held by one process at a time, and by its Git while HEAD moves.
    turn: File,
    /// Let go after `turn`, as fields are dropped in order: the next in this
    /// program then finds that free.
    _place: Place,
    journal: Journal,
    /// A folder for what is made on the way, new each time, so a Git that
    /// outlived an earlier commit writes into nothing of this one's.
    scratch: PathBuf,
    /// When to give up waiting for other programs.
    deadline: Instant,
    /// Whether its commit waits for another to be pushed with.
    pub is_local: bool,
    /// The stopped write that it settles.
    pub settles: Option<String>,
    /// What settling an earlier commit did.
    pub settled: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
struct Journal {
    /// What `lock` says, so that it is known from any other program's.
    token: String,
    state: State,
    /// HEAD when commits made past the brain were last told of.
    seen: Option<String>,
    /// The last commit that is to be pushed.
    #[serde(default)]
    due: Option<String>,
    /// Since then one was made that is not to be pushed for its own sake.
    #[serde(default)]
    is_local_since: bool,
    /// What is being written to the brain's files.
    #[serde(default)]
    operation: Option<Operation>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    #[default]
    Done,
    Taking,
    Built(Built),
}

/// A commit that HEAD may have moved to.
#[derive(Clone, Deserialize, Serialize)]
struct Built {
    commit: String,
    parent: Option<String>,
    files: Vec<Change>,
    /// Not to be pushed for its own sake.
    #[serde(default)]
    is_local: bool,
}

/// A file of the commit, by its path in the repository: what Git's index
/// held of it, and what the commit does. None is no such file.
#[derive(Clone, Deserialize, Serialize)]
struct Change {
    path: String,
    old: Option<Blob>,
    new: Option<Blob>,
}

pub struct Made {
    pub commit: String,
    parent: Option<String>,
    /// The files it changed, by their paths in the brain.
    pub files: Vec<String>,
}

/// What changed, by paths in the brain.
#[derive(Default)]
pub struct Changed {
    pub files: Vec<String>,
    /// Repositories of their own inside this one.
    pub repositories: Vec<String>,
}

/// Settles what an interrupted commit left in the repository of `pages`, and
/// says what that was; none when there is nothing to settle.
pub fn settle(pages: &Path, deadline: Instant) -> Result<Option<String>, Error> {
    let is_begun = Repo::of(pages)?.is_some_and(|repo| folder(&repo).exists());
    match is_begun {
        true => Ok(Turn::take(pages, deadline)?.settled.take()),
        false => Ok(None),
    }
}

/// The files in the brain at `pages` that differ from the last commit.
pub fn uncommitted(pages: &Path) -> Result<Vec<String>, Error> {
    match Repo::of(pages)? {
        Some(repo) => Ok(changed(&repo, pages, None)?.files),
        None => Ok(Vec::new()),
    }
}

/// The files of the brain at `pages` that its writes replaced and that are
/// kept, and the writes that are stopped.
pub fn kept(pages: &Path) -> Result<(Vec<Kept>, Vec<Stopped>), Error> {
    match Repo::of(pages)? {
        Some(repo) => {
            let dir = folder(&repo);
            Ok((placing::kept(&dir, &repo.prefix)?, placing::stopped(&dir)))
        }
        None => Ok((Vec::new(), Vec::new())),
    }
}

/// A version of a page: the commit that made it, and where the page was.
pub struct Version {
    pub commit: String,
    pub time: String,
    pub author: String,
    pub message: String,
    pub path: String,
}

/// The versions of the page at `path`, the newest first, also from where it
/// was before it was moved, and no more than `most`.
pub fn history(pages: &Path, path: &str, most: Option<usize>) -> Result<Vec<Version>, Error> {
    let Some(repo) = Repo::of(pages)? else {
        return Ok(Vec::new());
    };
    if repo.commit("HEAD")?.is_none() {
        return Ok(Vec::new());
    }
    let mut git = repo.git();
    git.args(["log", "--follow", "-z", "--name-only"])
        .arg("--format=%x01%H%x00%aI%x00%an%x00%s%x00");
    if let Some(most) = most {
        git.arg(format!("-n{most}"));
    }
    let said = out(git.arg("--").arg(format!("{}{path}", repo.prefix)))?;
    let mut at = path.to_owned();
    let mut found = Vec::new();
    for version in said.split(|byte| *byte == 1).skip(1) {
        let mut parts = (version.split(|byte| *byte == 0))
            .map(|part| String::from_utf8_lossy(part).trim().to_owned());
        let mut next = || parts.next().unwrap_or_default();
        let (commit, time, author, message) = (next(), next(), next(), next());
        // A merge names no file.
        let named = parts.find(|name| !name.is_empty());
        if let Some(inside) = named
            .as_deref()
            .and_then(|name| name.strip_prefix(&repo.prefix))
        {
            at = inside.to_owned();
        }
        found.push(Version {
            commit,
            time,
            author,
            message,
            path: at.clone(),
        });
    }
    Ok(found)
}

/// The bytes of `version`'s page; none where the commit deleted it.
pub fn bytes_of(pages: &Path, version: &Version) -> Result<Option<Vec<u8>>, Error> {
    match Repo::of(pages)? {
        Some(repo) => repo.file_at(&version.commit, &format!("{}{}", repo.prefix, version.path)),
        None => Ok(None),
    }
}

/// The last commit of the repository that the brain is in.
pub fn head(pages: &Path) -> Result<Option<String>, Error> {
    match Repo::of(pages)? {
        Some(repo) => repo.commit("HEAD"),
        None => Ok(None),
    }
}

/// The files right in `folder` of the brain, as `commit` has them.
pub fn files_in(pages: &Path, commit: &str, folder: &str) -> Result<Vec<String>, Error> {
    let Some(repo) = Repo::of(pages)? else {
        return Ok(Vec::new());
    };
    let folder = format!("{}{folder}/", repo.prefix);
    let said = out((repo.git())
        .args(["ls-tree", "-z", "--name-only", "--full-tree", commit, "--"])
        .arg(folder))?;
    let paths = parts(&said)?.into_iter();
    Ok((paths.filter_map(|path| path.strip_prefix(&repo.prefix)))
        .map(str::to_owned)
        .collect())
}

/// The file `path` of the brain as `commit` has it.
pub fn file_at(pages: &Path, commit: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
    match Repo::of(pages)? {
        Some(repo) => repo.file_at(commit, &format!("{}{path}", repo.prefix)),
        None => Ok(None),
    }
}

/// The files of the brain that commits after `since` changed, up to `to`, but
/// for the commit `own`. Nothing when a person has taken `since` out of the
/// history.
pub fn changed_since(
    pages: &Path,
    since: &str,
    to: &str,
    own: Option<&str>,
) -> Result<BTreeSet<String>, Error> {
    let mut changed = BTreeSet::new();
    let Some(repo) = Repo::of(pages)? else {
        return Ok(changed);
    };
    if repo.commit(since)?.is_none() {
        return Ok(changed);
    }
    let said = out((repo.git())
        .args(["log", "-z", "--name-only", "--no-renames", "-c"])
        .args(["--format=%x01%H%x00", &format!("{since}..{to}"), "--"]))?;
    for commit in said.split(|byte| *byte == 1).skip(1) {
        let mut parts = (commit.split(|byte| *byte == 0))
            .map(|part| String::from_utf8_lossy(part).trim_matches('\n').to_owned());
        if parts.next().as_deref() == own && own.is_some() {
            continue;
        }
        let paths = parts.filter_map(|path| Some(path.strip_prefix(&repo.prefix)?.to_owned()));
        changed.extend(paths.filter(|path| !path.is_empty()));
    }
    Ok(changed)
}

/// The last commit after `since` whose message begins with the line `title`.
pub fn called_since(pages: &Path, since: &str, title: &str) -> Result<Option<String>, Error> {
    let Some(repo) = Repo::of(pages)? else {
        return Ok(None);
    };
    if repo.commit(since)?.is_none() {
        return Ok(None);
    }
    let said = out((repo.git()).args(["log", "--format=%H %s", &format!("{since}..HEAD"), "--"]))?;
    let said = String::from_utf8_lossy(&said);
    let mut commits = said.lines().filter_map(|line| line.split_once(' '));
    Ok((commits.find(|(_, its)| *its == title)).map(|(commit, _)| commit.to_owned()))
}

/// What differs from HEAD, in the files or the index: under the paths
/// `asked`, or in all of the brain.
fn changed(repo: &Repo, pages: &Path, asked: Option<&[String]>) -> Result<Changed, Error> {
    let whole = vec![".".to_owned()];
    let asked = match asked {
        Some(asked) => &(asked.iter())
            .map(|path| inside(pages, path))
            .collect::<Result<Vec<_>, _>>()?,
        None => &whole,
    };
    let status = out(git::git(pages)
        .args(["status", "--porcelain", "-z", "--no-renames"])
        .args(["--untracked-files=all", "--"])
        .args(asked))?;
    let (mut files, mut repositories) = (BTreeSet::new(), BTreeSet::new());
    for part in parts(&status)? {
        let Some(path) = part
            .get(3..)
            .and_then(|path| path.strip_prefix(&repo.prefix))
        else {
            continue;
        };
        let file = pages.join(path);
        match path.ends_with('/') || file.is_dir() && file.join(".git").exists() {
            true => repositories.insert(path.to_owned()),
            false => files.insert(path.to_owned()),
        };
    }
    let is_under = |path: &str, folder: &str| {
        folder == "."
            || (path.strip_prefix(folder))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    // Named and the same as in HEAD is nothing to commit; named and not
    // known to Git is a mistake.
    let same: Vec<&String> = (asked.iter())
        .filter(|asked| {
            !(files.iter().chain(&repositories)).any(|path| is_under(path, asked)) && *asked != "."
        })
        .collect();
    if !same.is_empty() {
        let known = out(git::git(pages).args(["ls-files", "-z", "--"]).args(&same))?;
        let known = parts(&known)?;
        for path in same {
            if known.iter().any(|known| is_under(known, path)) {
                continue;
            }
            let why = match fs::symlink_metadata(pages.join(path)) {
                Ok(_) => "Git ignores it, or there is nothing in it",
                Err(_) => "there is no such file in the brain or in its last commit",
            };
            let message = format!("{path}: {why}; nothing was committed");
            return Err(Error::new("bad_request", message));
        }
    }
    Ok(Changed {
        files: files.into_iter().collect(),
        repositories: repositories.into_iter().collect(),
    })
}

/// The last commit of the brain in `repo` that is to be pushed.
pub fn due(repo: &Repo) -> Result<Option<Due>, Error> {
    let file = journal(&folder(repo));
    let journal: Journal = match fs::read(&file) {
        Ok(text) => serde_json::from_slice(&text)
            .map_err(|error| failed(format!("{}: {error}", file.display())))?,
        Err(error) if is_gone(&error) => return Ok(None),
        Err(error) => return Err(failed(format!("{}: {error}", file.display()))),
    };
    // One whose HEAD has moved may not be noted yet.
    let is_local_now = matches!(&journal.state, State::Built(built) if built.is_local);
    Ok(journal.due.map(|commit| Due {
        commit,
        is_local_since: journal.is_local_since || is_local_now,
    }))
}

/// The last commit that is to be pushed.
pub struct Due {
    pub commit: String,
    /// Since then one was made that is not to be pushed for its own sake.
    pub is_local_since: bool,
}

/// The committer's folder for the brain at `pages`, once it has one.
pub fn home(pages: &Path) -> Option<PathBuf> {
    let dir = folder(&Repo::of(pages).ok()??);
    dir.exists().then_some(dir)
}

/// The branch of a remote that HEAD's own is pushed to.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Branch {
    pub remote: String,
    /// Its whole name there.
    pub theirs: String,
    /// The name of where it was last seen, here.
    pub tracking: Option<String>,
}

impl Branch {
    /// None when HEAD is on no branch, or on one that goes nowhere.
    pub fn of(repo: &Repo) -> Result<Option<Branch>, Error> {
        let Ok(own) = line(repo.git().args(["symbolic-ref", "--quiet", "HEAD"])) else {
            return Ok(None);
        };
        let format = "%(push:remotename)%00%(push:remoteref)%00%(push)%00\
                      %(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)";
        let said = line((repo.git()).args(["for-each-ref", &format!("--format={format}"), &own]))?;
        let mut parts = said.split('\0').map(str::to_owned);
        let mut next = || parts.next().filter(|part| !part.is_empty());
        let (remote, named, tracking) = (next(), next(), next());
        let (from, upstream, followed) = (next(), next(), next());
        // Git names the branch there only where a push refspec does.
        let (theirs, tracking) = match (named, upstream) {
            (Some(named), _) => (named, tracking),
            (None, Some(upstream)) if remote == from => (upstream, followed),
            // Pushed to another remote than it follows: by its own name.
            (None, Some(_)) => (own, tracking),
            (None, None) => return Ok(None),
        };
        Ok(remote.map(|remote| Branch {
            remote,
            theirs,
            tracking,
        }))
    }
}

fn folder(repo: &Repo) -> PathBuf {
    repo.index.with_file_name(FOLDER)
}

fn scratch(dir: &Path) -> PathBuf {
    dir.join(format!("scratch-{}", token()))
}

fn journal(dir: &Path) -> PathBuf {
    dir.join("journal")
}

impl Turn {
    /// Waits for the turn and settles what an earlier commit left.
    pub fn take(pages: &Path, deadline: Instant) -> Result<Turn, Error> {
        let repo = Repo::of(pages)?.ok_or_else(|| {
            let message = format!(
                "{} is in no Git repository, and a brain keeps its history in one; run git init \
                 there",
                pages.display()
            );
            Error::new("no_repository", message)
        })?;
        let dir = folder(&repo);
        let turn = (fs::create_dir_all(&dir))
            .and_then(|()| File::create(dir.join("turn")))
            .map_err(|error| failed(format!("{}: {error}", dir.display())))?;
        let busy = || {
            let message = "other commits to this brain are still under way; try again";
            Error::new("git_busy", message)
        };
        let place = Place::first(&dir, deadline).ok_or_else(busy)?;
        loop {
            match turn.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(LOOK),
                Err(TryLockError::WouldBlock) => return Err(busy()),
                Err(TryLockError::Error(error)) => {
                    return Err(failed(format!("{}: {error}", dir.display())));
                }
            }
        }
        let read = match fs::read(journal(&dir)) {
            Ok(text) => serde_json::from_slice(&text).map_err(|error| error.to_string()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Journal::default()),
            Err(error) => Err(error.to_string()),
        };
        let journal = read.map_err(|error| {
            unclear(format!(
                "{} does not read ({error}), so what the last commit did is not known",
                journal(&dir).display()
            ))
        })?;
        let mut turn = Turn {
            scratch: scratch(&dir),
            repo,
            dir,
            turn,
            _place: place,
            journal,
            deadline,
            is_local: false,
            settles: None,
            settled: None,
        };
        turn.clear_scratch();
        turn.settled = turn.settle()?;
        turn.close()?;
        Ok(turn)
    }

    /// The same once nothing of Git's holds up a commit. Others have their
    /// turns while it waits.
    pub fn take_free(pages: &Path, deadline: Instant) -> Result<Turn, Error> {
        let mut settled = None;
        loop {
            let mut turn = Turn::take(pages, deadline)?;
            settled = turn.settled.take().or(settled);
            let Some(why) = turn.held_up()? else {
                turn.settled = settled;
                return Ok(turn);
            };
            if Instant::now() >= deadline {
                return Err(busy(&why));
            }
            drop(turn);
            at("held up");
            thread::sleep(LOOK);
        }
    }

    /// What a commit would wait for now.
    fn held_up(&self) -> Result<Option<String>, Error> {
        if let Some(why) = self.under_way()? {
            return Ok(Some(why));
        }
        if fs::symlink_metadata(self.index_lock()).is_ok() {
            return Ok(Some(self.held_by_another()));
        }
        let locks = self.repo.locks_on_head()?;
        let held = (locks.iter()).find(|lock| fs::symlink_metadata(lock).is_ok());
        Ok(held.map(|lock| format!("another Git command holds {}", lock.display())))
    }

    fn clear_scratch(&self) {
        let found = fs::read_dir(&self.dir).into_iter().flatten().flatten();
        for entry in found {
            if entry.file_name().to_string_lossy().starts_with("scratch-") {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    /// Where the brain's copies are.
    pub fn copies(&self) -> PathBuf {
        self.scratch.join("files").join(&self.repo.prefix)
    }

    fn of_repo(&self, path: &str) -> String {
        format!("{}{path}", self.repo.prefix)
    }

    /// As [`changed`] says.
    pub fn changed(&self, pages: &Path, asked: Option<&[String]>) -> Result<Changed, Error> {
        changed(&self.repo, pages, asked)
    }

    /// Copies `files` as they are now, in place of any copied before. One
    /// that is gone has no copy.
    pub fn copy(&mut self, files: &[String]) -> Result<(), Error> {
        self.clear_scratch();
        self.scratch = scratch(&self.dir);
        self.journal.token = token();
        let copies = self.scratch.join("files");
        let mut folders = BTreeSet::new();
        for file in files {
            let path = self.of_repo(file);
            copy(&self.repo.top.join(&path), &copies.join(&path))
                .map_err(|error| failed(format!("{file} cannot be copied: {error}")))?;
            folders.extend(Path::new(&path).ancestors().skip(1).map(Path::to_owned));
        }
        // How Git is to store a file is said beside it: what encrypts a page,
        // for one, must not be missed.
        for folder in folders {
            let file = folder.join(".gitattributes");
            let to = copies.join(&file);
            if fs::symlink_metadata(&to).is_err() {
                copy(&self.repo.top.join(&file), &to)
                    .map_err(|error| failed(format!("{}: {error}", file.display())))?;
            }
        }
        fs::create_dir_all(&copies).map_err(|error| failed(error.to_string()))
    }

    /// Commits the copies of `files`; none when that changes nothing.
    pub fn commit(&mut self, message: &str, files: &[String]) -> Result<Option<Made>, Error> {
        self.refuse_stopped(files)?;
        let paths: Vec<String> = files.iter().map(|file| self.of_repo(file)).collect();
        self.commit_files(message, &paths)
    }

    /// The same by their paths in the repository, with the journal's
    /// operation, if it has one. Refused, all is as it was.
    fn commit_files(&mut self, message: &str, paths: &[String]) -> Result<Option<Made>, Error> {
        match self.run(message, paths) {
            Ok(made) => {
                // The commit stands; what is left over is put away later.
                let _ = self.close();
                Ok(made)
            }
            Err(error) if error.code == "commit_unfinished" => Err(error),
            Err(error) => Err(self.refuse(error)),
        }
    }

    /// Every step. An error other than `commit_unfinished` means that HEAD is
    /// where it was, and leaves Git's lock and the files as they are.
    fn run(&mut self, message: &str, paths: &[String]) -> Result<Option<Made>, Error> {
        let lock = self.dir.join("lock");
        if self.is_lock_ours()? {
            self.unlock()?;
        }
        if self.journal.token.is_empty() {
            self.journal.token = token();
        }
        (remove(&lock).and_then(|()| write(&lock, self.journal.token.as_bytes())))
            .map_err(|error| failed(format!("{}: {error}", lock.display())))?;
        self.note(State::Taking)?;
        at("journaled");
        self.lock()?;
        let built = match self.build(message, paths) {
            Ok(Some(built)) => built,
            // HEAD may have moved, and only looking again can tell.
            Err(error) if matches!(self.journal.state, State::Built(_)) => {
                return Err(unfinished(format!(
                    "it is not known whether the commit was made ({}); the next commit settles \
                     that, or brain repair with the server stopped",
                    error.message
                )));
            }
            Err(error) => return Err(error),
            Ok(None) => {
                self.release()?;
                return Ok(None);
            }
        };
        let finished = (self.repo.commit("HEAD")).and_then(|head| {
            let head = head.filter(|head| *head != built.commit);
            self.finish(&built, head.as_deref())
        });
        finished.map_err(|error| {
            unfinished(format!(
                "commit {} is made, but Git's index does not have it yet ({}); the next commit \
                 finishes that, or brain repair with the server stopped",
                built.commit, error.message
            ))
        })?;
        // As git commit does: many small objects become few packs. That may
        // take seconds, which nobody has to wait for.
        let mut tidy = self.repo.git();
        tidy.args(["maintenance", "run", "--auto", "--quiet"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        thread::spawn(move || tidy.status());
        Ok(Some(Made {
            files: (built.files.iter())
                .map(|file| file.path[self.repo.prefix.len()..].to_owned())
                .collect(),
            commit: built.commit,
            parent: built.parent,
        }))
    }

    /// Step 1: takes Git's lock on the index, with no merge under way.
    fn lock(&self) -> Result<(), Error> {
        let (lock, held) = (self.dir.join("lock"), self.index_lock());
        loop {
            // Looked at first, so one who ends a merge never meets the lock.
            let mut busy = self.under_way()?;
            if busy.is_none() {
                match fs::hard_link(&lock, &held) {
                    Ok(()) => {
                        self.sync()?;
                        at("linked");
                        busy = self.under_way()?;
                        if busy.is_none() {
                            return Ok(());
                        }
                        self.unlock()?;
                    }
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                        busy = Some(self.held_by_another());
                    }
                    Err(error) => return Err(failed(format!("{}: {error}", held.display()))),
                }
            }
            if Instant::now() >= self.deadline {
                return Err(self::busy(&busy.unwrap_or_default()));
            }
            thread::sleep(LOOK);
        }
    }

    fn held_by_another(&self) -> String {
        format!(
            "another Git command holds {}; when none is running, an interrupted one left it, and \
             it may be deleted",
            self.index_lock().display()
        )
    }

    /// What a person has begun in the repository and not finished.
    fn under_way(&self) -> Result<Option<String>, Error> {
        let of_git = |name: &str| self.repo.index.with_file_name(name).exists();
        let what = if of_git("MERGE_HEAD") {
            "merge"
        } else if of_git("rebase-merge") || of_git("rebase-apply") {
            "rebase"
        } else if self.repo.commit("CHERRY_PICK_HEAD")?.is_some() {
            "cherry-pick"
        } else if self.repo.commit("REVERT_HEAD")?.is_some() {
            "revert"
        } else if of_git("sequencer") {
            "cherry-pick or revert"
        } else {
            return Ok(None);
        };
        Ok(Some(format!(
            "a {what} is under way in {}; finish it or end it with Git (git status says how), \
             then commit again",
            self.repo.top.display()
        )))
    }

    /// Steps 2 to 4. An answer means HEAD moved, an error or none that it
    /// did not.
    fn build(&mut self, message: &str, paths: &[String]) -> Result<Option<Built>, Error> {
        let copies = (self.new_files()).unwrap_or_else(|| self.scratch.join("files"));
        let tree = self.scratch.join("tree");
        fs::create_dir_all(&self.scratch).map_err(|error| failed(error.to_string()))?;
        loop {
            let parent = self.repo.commit("HEAD")?;
            remove(&tree).map_err(|error| failed(error.to_string()))?;
            if let Some(parent) = &parent {
                out((self.repo.with_index(&tree)).args(["read-tree", parent]))?;
            }
            let before = self.repo.entries(&tree, paths)?;
            let (there, gone): (Vec<&String>, Vec<&String>) =
                (paths.iter()).partition(|path| fs::symlink_metadata(copies.join(path)).is_ok());
            for (how, paths) in [("--force-remove", gone), ("--add", there)] {
                if paths.is_empty() {
                    continue;
                }
                let names = paths
                    .iter()
                    .map(|path| format!("{path}\0"))
                    .collect::<String>();
                let mut git = self.repo.with_index(&tree);
                git.env("GIT_DIR", &self.repo.git_dir)
                    .env("GIT_WORK_TREE", &copies)
                    .arg("-C")
                    .arg(&copies)
                    .args(["update-index", how, "-z", "--stdin"]);
                fed(&mut git, names.into_bytes())?;
            }
            let after = self.repo.entries(&tree, paths)?;
            if let Some(operation) = &self.journal.operation {
                operation.is_on(&before.held, &after.held)?;
            }
            let index = self.repo.entries(&self.repo.index, paths)?;
            self.refuse_staged(paths, &before, &after, &index)?;
            let files: Vec<Change> = (paths.iter())
                .filter(|path| before.held.get(*path) != after.held.get(*path))
                .map(|path| Change {
                    path: path.clone(),
                    old: index.held.get(path).cloned(),
                    new: after.held.get(path).cloned(),
                })
                .collect();
            if files.is_empty() {
                self.place()?;
                return Ok(None);
            }
            let written = line(self.repo.with_index(&tree).arg("write-tree"))?;
            // It does not read the setting itself.
            let signs = (self.repo.git())
                .args(["config", "--type=bool", "commit.gpgSign"])
                .output()
                .is_ok_and(|said| said.stdout.starts_with(b"true"));
            let make = |named: &[String]| {
                let mut git = self.repo.git();
                git.args(as_settings(named)).args(["commit-tree", &written]);
                if let Some(parent) = &parent {
                    git.args(["-p", parent]);
                }
                if signs {
                    git.arg("-S");
                }
                fed(&mut git, format!("{}\n", message.trim()).into_bytes())
            };
            let made = make(&[]).or_else(|error| match self.repo.unnamed() {
                lacks if lacks.is_empty() => Err(error),
                lacks => make(&lacks),
            })?;
            let built = Built {
                commit: String::from_utf8_lossy(&made).trim().to_owned(),
                parent,
                files,
                is_local: self.is_local,
            };
            at("built");
            self.place()?;
            self.note(State::Built(built.clone()))?;
            at("noted");
            let Some(error) = self.move_head(&built, message)? else {
                at("moved");
                return Ok(Some(built));
            };
            self.note(State::Taking)?;
            if Instant::now() >= self.deadline {
                return Err(error);
            }
            thread::sleep(LOOK);
        }
    }

    /// Step 4: none once HEAD has moved, else why it did not. An error is not
    /// knowing which.
    fn move_head(&self, built: &Built, message: &str) -> Result<Option<Error>, Error> {
        let subject = message.trim().lines().next().unwrap_or_default();
        let parent = built.parent.as_ref().unwrap_or(&self.repo.zero);
        // The turn goes with it: should this process be killed, nobody
        // settles the commit while HEAD may still move.
        let turn = (self.turn.try_clone()).map_err(|error| failed(error.to_string()))?;
        let moved = out(self
            .repo
            .git()
            .env("LC_ALL", "C")
            .args(["update-ref", "-m", &format!("commit: {subject}"), "HEAD"])
            .args([&built.commit, parent])
            .stdin(turn));
        match moved {
            Ok(_) => Ok(None),
            // A hook of the repository's may fail once it has moved, and
            // others may have built on it since.
            Err(error) => match self.repo.commit("HEAD")? {
                Some(head) if self.repo.is_in(&built.commit, &head)? => Ok(None),
                _ if error.message.contains(".lock': File exists") => Ok(Some(Error::new(
                    "git_busy",
                    format!(
                        "nothing was committed: another Git command holds the branch, or an \
                         interrupted one left its lock, which may then be deleted. {}",
                        error.message
                    ),
                ))),
                _ => Ok(Some(error)),
            },
        }
    }

    /// Step 2.
    fn refuse_staged(
        &self,
        paths: &[String],
        before: &Entries,
        after: &Entries,
        index: &Entries,
    ) -> Result<(), Error> {
        let refused = |path: &str, what: &str| {
            let top = self.repo.top.display();
            Error::new(
                "staged_otherwise",
                format!("{path} {what} (in {top}). Nothing was committed."),
            )
        };
        if let Some(path) = index.unmerged.first() {
            let what = "has a merge conflict in Git's index; settle it and git add the file";
            return Err(refused(path, what));
        }
        for path in paths {
            let of = |entries: &Entries| entries.held.get(path).cloned();
            let (head, file, staged) = (of(before), of(after), of(index));
            // `git add -N` stages an empty file, with nothing in it to lose.
            let is_empty = (staged.as_ref())
                .is_some_and(|blob| EMPTY.iter().any(|empty| blob.hash.starts_with(empty)));
            if staged == head || staged == file || head.is_none() && is_empty {
                continue;
            }
            let named = quoted(path);
            let what = match staged {
                Some(_) => format!(
                    "is staged in another version than the file. To commit the staged one, run \
                     git commit. To drop it and commit the file, run git restore --staged -- \
                     {named}, then brain commit again"
                ),
                None => format!(
                    "is staged as deleted, and the file is there. To commit the deletion, run \
                     git commit. To keep the file, run git restore --staged -- {named}, then brain \
                     commit again"
                ),
            };
            return Err(refused(path, &what));
        }
        Ok(())
    }

    /// Steps 5 and 6, with Git's lock held. `head` is where HEAD is, when that
    /// may be past the commit.
    fn finish(&mut self, built: &Built, head: Option<&str>) -> Result<(), Error> {
        let files = self.behind(built, head)?;
        if !files.is_empty() {
            let next = self.scratch.join("next");
            let wrong = |error: io::Error| failed(format!("{}: {error}", next.display()));
            fs::create_dir_all(&self.scratch).map_err(wrong)?;
            match fs::metadata(&self.repo.index) {
                Ok(index) => {
                    fs::copy(&self.repo.index, &next).map_err(wrong)?;
                    // Git reads again what changed no earlier than its index
                    // did, so a newer index would hide a file edited in the
                    // same moment as it was staged.
                    let file = File::options().write(true).open(&next).map_err(wrong)?;
                    (index.modified().and_then(|then| file.set_modified(then))).map_err(wrong)?;
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(wrong(error)),
            }
            let entries: Vec<_> = (files.iter())
                .map(|file| (file.path.as_str(), file.new.as_ref()))
                .collect();
            self.repo.set(&next, &entries)?;
            (File::options().write(true).open(&next))
                .and_then(|file| file.sync_all())
                .and_then(|()| fs::rename(&next, &self.repo.index))
                .map_err(wrong)?;
            self.sync()?;
        }
        at("indexed");
        self.is_due(built);
        self.release()
    }

    /// The files of a commit in HEAD's history whose version in Git's index
    /// is the one from before it, while HEAD has the commit's.
    fn behind<'a>(&self, built: &'a Built, head: Option<&str>) -> Result<Vec<&'a Change>, Error> {
        let paths: Vec<String> = built.files.iter().map(|file| file.path.clone()).collect();
        let index = self.repo.entries(&self.repo.index, &paths)?;
        let of_head = match head {
            Some(head) => {
                let tree = self.scratch.join("head");
                fs::create_dir_all(&self.scratch)
                    .and_then(|()| remove(&tree))
                    .map_err(|error| failed(error.to_string()))?;
                out((self.repo.with_index(&tree)).args(["read-tree", head]))?;
                Some(self.repo.entries(&tree, &paths)?)
            }
            None => None,
        };
        Ok((built.files.iter())
            .filter(|file| {
                file.old != file.new
                    && !index.unmerged.contains(&file.path)
                    && index.held.get(&file.path) == file.old.as_ref()
                    && (of_head.as_ref())
                        .is_none_or(|head| head.held.get(&file.path) == file.new.as_ref())
            })
            .collect())
    }

    /// What [`release`](Self::release) journals says then that it is to be
    /// pushed, so no kill after that forgets it.
    fn is_due(&mut self, built: &Built) {
        self.journal.is_local_since = built.is_local;
        if !built.is_local {
            self.journal.due = Some(built.commit.clone());
        }
    }

    /// Gives Git's lock back, if it is held, and journals that all is done.
    fn release(&mut self) -> Result<(), Error> {
        if self.is_lock_ours()? {
            self.unlock()?;
        }
        at("released");
        self.journal.operation = None;
        self.note(State::Done)?;
        at("done");
        Ok(())
    }

    fn unlock(&self) -> Result<(), Error> {
        let held = self.index_lock();
        fs::remove_file(&held).map_err(|error| failed(format!("{}: {error}", held.display())))?;
        self.sync()
    }

    fn index_lock(&self) -> PathBuf {
        let mut name = self.repo.index.clone().into_os_string();
        name.push(".lock");
        name.into()
    }

    /// Whether Git's lock is the one this brain took: its own file under
    /// another name, with the token that the journal says.
    fn is_lock_ours(&self) -> Result<bool, Error> {
        let held = self.index_lock();
        let is_ours = || -> io::Result<bool> {
            let found = fs::symlink_metadata(&held)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let own = fs::symlink_metadata(self.dir.join("lock"))?;
                if (own.dev(), own.ino()) != (found.dev(), found.ino()) {
                    return Ok(false);
                }
            }
            Ok(found.is_file() && fs::read(&held)? == self.journal.token.as_bytes())
        };
        match is_ours() {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            is_ours => is_ours.map_err(|error| failed(format!("{}: {error}", held.display()))),
        }
    }

    /// Finishes or lets go what an interrupted commit left, and says which.
    /// It may be interrupted itself.
    fn settle(&mut self) -> Result<Option<String>, Error> {
        let is_writing = self.journal.operation.is_some();
        let built = match &self.journal.state {
            State::Done => return self.resume(),
            State::Taking if is_writing => return self.resume(),
            State::Taking => None,
            State::Built(built) => Some(built.clone()),
        };
        let Some(built) = built else {
            self.release()?;
            return Ok(Some(
                "a commit was interrupted before it was made; nothing was committed".into(),
            ));
        };
        let commit = built.commit.clone();
        let mut is_ours = self.is_lock_ours()?;
        while !is_ours && fs::symlink_metadata(self.index_lock()).is_ok() {
            if Instant::now() >= self.deadline {
                return Err(unfinished(format!(
                    "commit {commit} was interrupted, and what it left is not settled yet: {}",
                    self.held_by_another()
                )));
            }
            thread::sleep(LOOK);
            is_ours = self.is_lock_ours()?;
        }
        let head = self.repo.commit("HEAD")?;
        let is_made = match &head {
            Some(head) => self.repo.is_in(&commit, head)?,
            None => false,
        };
        if head == built.parent {
            if is_writing {
                return self.resume();
            }
            self.release()?;
            return Ok(Some(format!(
                "commit {commit} was interrupted before HEAD moved to it; nothing was committed"
            )));
        }
        if is_ours && is_made {
            let head = head.filter(|head| *head != commit);
            self.finish(&built, head.as_deref())?;
            return Ok(Some(format!(
                "commit {commit} was interrupted once it was made; Git's index has it now"
            )));
        }
        if !is_made && built.is_local {
            // HEAD went on from before it. It may be in there under another
            // hash, as after a rebase.
            self.journal.is_local_since = true;
        }
        let top = quoted(&self.repo.top.display().to_string());
        let lock = self.index_lock();
        let behind = match &head {
            Some(head) => self.behind(&built, Some(head))?,
            // A branch with no commit has nothing to undo.
            None => Vec::new(),
        };
        // HEAD went somewhere else. Where the index is as it was and agrees
        // with that, nothing of the commit is in the repository.
        if is_ours && !(behind.is_empty() && self.is_index_as_it_was(&built)?) {
            return Err(unclear(format!(
                "commit {commit} was interrupted; HEAD in {top} does not have it, and Git's index \
                 is neither as it was nor as HEAD. git status shows what is staged. When no Git \
                 command runs, delete {} and run brain repair with the server stopped",
                lock.display()
            )));
        }
        // Git's lock is gone: removed in step 6, or by a person before step 5.
        // Then these files may as well have been staged so on purpose.
        if !behind.is_empty() {
            let paths: Vec<String> = behind.iter().map(|file| quoted(&file.path)).collect();
            let paths = paths.join(" ");
            return Err(unclear(format!(
                "commit {commit} was interrupted and {} was then deleted, so Git's index still has \
                 the version from before it of: {paths}. A plain git commit would undo them. To \
                 keep what is committed, run git -C {top} restore --staged -- {paths}, then \
                 commit again",
                lock.display()
            )));
        }
        if is_writing && !is_made {
            return self.resume();
        }
        if is_made {
            self.is_due(&built);
        }
        self.release()?;
        Ok(Some(match is_made {
            true => format!(
                "commit {commit} was interrupted once it was finished; nothing was left to do"
            ),
            false => format!(
                "commit {commit} was interrupted and is not in HEAD's history; the files are as \
                 they were"
            ),
        }))
    }

    fn is_index_as_it_was(&self, built: &Built) -> Result<bool, Error> {
        let paths: Vec<String> = built.files.iter().map(|file| file.path.clone()).collect();
        let index = self.repo.entries(&self.repo.index, &paths)?;
        Ok(index.unmerged.is_empty()
            && (built.files.iter()).all(|file| index.held.get(&file.path) == file.old.as_ref()))
    }

    /// Merges what the remote's branch has, whatever the user's settings
    /// would have Git do, and says how many commits that brought. Where an
    /// edited or staged file would be lost it is refused. A conflict stays as
    /// Git left it, for a person to finish. Once `is_over` the remote is no
    /// longer waited for.
    pub fn pull(&mut self, is_over: impl Fn() -> bool) -> Result<usize, Error> {
        if let Some(busy) = self.under_way()? {
            return Err(Error::new(
                "git_busy",
                format!("nothing was pulled: {busy}"),
            ));
        }
        let of_branch = |format: &str| -> Result<String, Error> {
            let own = line(self.repo.git().args(["symbolic-ref", "--quiet", "HEAD"]))
                .map_err(|_| Error::new("no_remote", "HEAD is on no branch; nothing was pulled"))?;
            line((self.repo.git()).args(["for-each-ref", &format!("--format={format}"), &own]))
        };
        let (remote, theirs) = (
            of_branch("%(upstream:remotename)")?,
            of_branch("%(upstream)")?,
        );
        if remote.is_empty() || theirs.is_empty() {
            let message = "the branch follows no branch on a remote; git push -u or git branch \
                           --set-upstream-to names one";
            return Err(Error::new("no_remote", message));
        }
        at("to fetch");
        let said = remote::run(remote::fetch(&self.repo, &remote), is_over)?;
        if let Some(why) = said.failure() {
            let message = format!("nothing was pulled, as {remote} could not be read: {why}");
            return Err(Error::new("no_remote", message));
        }
        at("fetched");
        let before = self.repo.commit("HEAD")?;
        if let Some(before) = &before {
            self.refuse_merge(before, &theirs)?;
        }
        // The turn goes with it, as with HEAD's other moves.
        let turn = (self.turn.try_clone()).map_err(|error| failed(error.to_string()))?;
        let merged = (self.repo.git())
            .env("LC_ALL", "C")
            .args(as_settings(&self.repo.unnamed()))
            .args(["-c", "merge.autoStash=false", "merge", "--no-edit", "--ff"])
            .args(["--commit", "--no-squash", "--quiet", &theirs])
            .stdin(turn)
            .output()
            .map_err(|error| failed(format!("git did not run: {error}")))?;
        at("merged");
        let head = self.repo.commit("HEAD")?;
        if !merged.status.success() {
            let said = [merged.stdout, merged.stderr].concat();
            let said = String::from_utf8_lossy(&said).trim().to_owned();
            return Err(match self.under_way()? {
                Some(_) => Error::new(
                    "merge_conflict",
                    format!(
                        "the pull met a conflict, which is yours to finish in {}: mend the files, \
                         then git add them and git commit, or git merge --abort. Commits to the \
                         brain wait until then.\n{said}",
                        self.repo.top.display()
                    ),
                ),
                None => Error::new("pull_refused", format!("nothing was merged: {said}")),
            });
        }
        let brought = match (&before, &head) {
            (Some(before), Some(head)) => {
                let range = format!("{before}..{head}");
                line((self.repo.git()).args(["rev-list", "--count", &range]))?
                    .parse()
                    .unwrap_or_default()
            }
            _ => 0,
        };
        // A pull is the user's word to share what they have.
        self.journal.due = head;
        self.journal.is_local_since = false;
        self.note(State::Done)?;
        Ok(brought)
    }

    /// Refuses a merge of `theirs` that Git would: where staged or edited
    /// files are in its way, Git takes them out of the folder and puts them
    /// back, and killed between the two it would leave them out.
    fn refuse_merge(&self, head: &str, theirs: &str) -> Result<(), Error> {
        let names = |args: &[&str]| -> Result<BTreeSet<String>, Error> {
            let said = out((self.repo.git()).args(args))?;
            Ok(parts(&said)?.into_iter().map(str::to_owned).collect())
        };
        let refused = |why: &str, files: Vec<&String>| {
            let files: Vec<&str> = files.into_iter().map(String::as_str).collect();
            let message = format!("nothing was merged: {why}: {}", files.join(", "));
            Err(Error::new("pull_refused", message))
        };
        if self.repo.is_in(theirs, head)? {
            return Ok(());
        }
        let staged = names(&[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            head,
        ])?;
        if !staged.is_empty() && !self.repo.is_in(head, theirs)? {
            let why = "Git merges only with nothing staged; commit or unstage";
            return refused(why, staged.iter().collect());
        }
        let range = format!("{head}...{theirs}");
        let coming = names(&["diff", "--name-only", "--no-renames", "-z", &range])?;
        let mut changed = names(&["diff", "--name-only", "--no-renames", "-z"])?;
        changed.extend(names(&[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
        ])?);
        changed.extend(staged);
        match changed.intersection(&coming).collect::<Vec<_>>() {
            lost if lost.is_empty() => Ok(()),
            lost => refused(
                "it would overwrite what is changed here; commit first",
                lost,
            ),
        }
    }

    /// The files in the brain that commits made past it have changed since
    /// this was last asked, up to the commit `made` or to HEAD.
    pub fn outside(&mut self, made: Option<&Made>) -> Result<Vec<String>, Error> {
        let head = match made {
            Some(made) => made.parent.clone(),
            None => self.repo.commit("HEAD")?,
        };
        let mut files = Vec::new();
        if let (Some(seen), Some(head)) = (&self.journal.seen, &head)
            && seen != head
            // One that a person has taken out of the history may be gone.
            && self.repo.commit(seen)?.is_some()
        {
            let names = out((self.repo.git()).args([
                "diff-tree",
                "-r",
                "-z",
                "--name-only",
                "--no-renames",
                seen,
                head,
            ]))?;
            files = parts(&names)?
                .into_iter()
                .filter_map(|path| path.strip_prefix(&self.repo.prefix))
                .map(str::to_owned)
                .collect();
        }
        let seen = made.map(|made| made.commit.clone()).or(head);
        if self.journal.seen != seen {
            self.journal.seen = seen;
            self.note(State::Done)?;
        }
        Ok(files)
    }

    fn note(&mut self, state: State) -> Result<(), Error> {
        self.journal.state = state;
        let file = journal(&self.dir);
        replace(&file, &self.journal)
            .map_err(|error| failed(format!("{}: {error}", file.display())))
    }

    /// Puts the names beside Git's index on the disk.
    fn sync(&self) -> Result<(), Error> {
        let folder = self.repo.index.parent().unwrap_or(&self.repo.git_dir);
        sync_folder(folder).map_err(|error| failed(format!("{}: {error}", folder.display())))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.clear_scratch();
    }
}

fn busy(why: &str) -> Error {
    Error::new("git_busy", format!("nothing was committed: {why}"))
}

fn unfinished(message: String) -> Error {
    Error::new("commit_unfinished", message)
}

fn unclear(message: String) -> Error {
    Error::new("commit_unclear", message)
}

/// `word` as a shell reads it back.
fn quoted(word: &str) -> String {
    let is_plain = |letter: char| letter.is_alphanumeric() || "/._-+@%".contains(letter);
    match word.chars().all(is_plain) {
        true => word.to_owned(),
        false => format!("'{}'", word.replace('\'', "'\\''")),
    }
}

/// `path` from the brain's folder, as an agent names it: from there, or whole.
pub fn inside(pages: &Path, path: &str) -> Result<String, Error> {
    let outside = || {
        let message = format!("{path} is not in the brain's folder {}", pages.display());
        Error::new("bad_request", message)
    };
    let given = Path::new(path);
    let given = match given.is_absolute() {
        true => (given.strip_prefix(pages).ok())
            .or_else(|| given.strip_prefix(pages.canonicalize().ok()?).ok())
            .ok_or_else(outside)?,
        false => given,
    };
    let mut inside = Vec::new();
    for part in given.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(part) => inside.push(part.to_str().ok_or_else(outside)?),
            _ => return Err(outside()),
        }
    }
    Ok(match inside.is_empty() {
        true => ".".into(),
        false => inside.join("/"),
    })
}

/// Copies a file as it is at one moment: nothing when it is gone, and a link
/// as a link.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..5 {
        let found = match fs::symlink_metadata(from) {
            Ok(found) => found,
            Err(error) if is_gone(&error) => return Ok(()),
            Err(error) => return Err(error),
        };
        if found.is_dir() {
            return Ok(());
        }
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder)?;
        }
        remove(to)?;
        #[cfg(unix)]
        if found.is_symlink() {
            return std::os::unix::fs::symlink(fs::read_link(from)?, to);
        }
        let mut file = match pages::open(from) {
            Ok((file, _)) => file,
            Err(error) if is_gone(&error) => continue,
            Err(error) => return Err(error),
        };
        let before = file.metadata()?;
        let mut copy = File::create(to)?;
        let length = io::copy(&mut file, &mut copy)?;
        copy.set_permissions(before.permissions())?;
        let after = file.metadata()?;
        // Written meanwhile, it may be half of one version and half of another.
        if length == after.len() && before.modified()? == after.modified()? {
            return Ok(());
        }
    }
    Err(io::Error::other("it keeps changing; try again"))
}

pub(crate) fn is_gone(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// Puts `what` in `file` whole, on the disk, in place of what it held.
pub fn replace(file: &Path, what: &impl Serialize) -> io::Result<()> {
    let next = file.with_extension("next");
    write(&next, &serde_json::to_vec(what)?)?;
    fs::rename(&next, file)?;
    sync_folder(file.parent().unwrap_or(file))
}

pub fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if !is_gone(&error) => Err(error),
        _ => Ok(()),
    }
}

/// Writes a new file, and its bytes onto the disk.
fn write(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(file)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// A name no other commit has: each state hashes with random keys of its own.
pub fn token() -> String {
    let random = || RandomState::new().hash_one((std::process::id(), Instant::now()));
    format!("{:016x}{:016x}", random(), random())
}

/// A point between two steps, where a test looks on or kills the process.
pub fn at(point: &str) {
    #[cfg(test)]
    tests::at(point);
    #[cfg(not(test))]
    let _ = point;
}
