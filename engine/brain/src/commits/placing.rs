//! Pages the brain itself writes, moves and deletes. No program can keep an
//! editor that has a file open from saving into it, so a page is never
//! written over or removed: its file is moved into a folder of its own, where
//! a late save lands, and the new one is put only where nothing is.
//!
//! An operation is in `writing/<id>` while it runs:
//!
//! - `new/` has the files as they are to be, and is what is committed;
//! - `old/files/` gets the files as they were, each compared, once nobody can
//!   find it under the page's name, with what the operation was made from;
//! - `placed/` has the new ones again, each the same file as the page it
//!   becomes, which tells a page put here from one that somebody else wrote;
//! - `old/undone/` gets the new ones that had to go again, and one that
//!   others have since taken the page away from.
//!
//! The journal names the operation from before the first file moves until HEAD
//! has its commit. Each step can be told from the files alone, so after an
//! interruption the same steps run again. A file that is in neither its old
//! nor its new version is somebody's: the operation moves to `stopped/<id>`,
//! whose files nothing here writes to until a person has settled it. When an
//! operation is over, `old` becomes `kept/<id>`, which only
//! the user's command clears.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use ahjo_core::Error;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::git::{Blob, failed, sync_folder};
use super::{Made, State, Turn, at, changed, is_gone, quoted, remove, token, unfinished, write};
use crate::pages;

/// Somebody's version of a page is in the way.
pub const EDITED: &str = "page_edited";
pub const STOPPED: &str = "write_stopped";

/// A file an operation changes, by its path in the brain. None is no file.
#[derive(Clone)]
pub struct Write {
    pub path: String,
    /// What the new one was made from.
    pub old: Option<Vec<u8>>,
    pub new: Option<Vec<u8>>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Operation {
    id: String,
    pub(super) message: String,
    files: Vec<Step>,
    /// It is being taken back.
    #[serde(default)]
    is_undone: bool,
}

/// A file by its path in the repository, and the hashes of its bytes.
#[derive(Clone, Deserialize, Serialize)]
struct Step {
    path: String,
    old: Option<String>,
    new: Option<String>,
    /// What HEAD had of it.
    head: Option<Blob>,
    /// What is replaced was never committed, so it is somebody's work.
    #[serde(default)]
    is_edit: bool,
}

/// An operation that was interrupted and then met somebody's version.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Stopped {
    pub id: String,
    /// By their paths in the brain.
    pub paths: Vec<String>,
    pub message: String,
    pub why: String,
}

/// A file that is kept.
#[derive(Clone, Debug)]
pub struct Kept {
    /// What names it: the operation, its place there and, for somebody's
    /// edit, the start of its hash. So an id stands for what was shown by it.
    pub id: String,
    /// The page it was.
    pub path: String,
    pub file: PathBuf,
    pub bytes: u64,
    hash: String,
    /// It is not what was committed: somebody's edit.
    pub is_edit: bool,
    /// Its write is stopped, and has to be settled before this can go.
    is_stopped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settle {
    /// Put the operation's files in place and commit them.
    Finish,
    /// Put the last commit's files back.
    Undo,
    /// Leave the files as they are now.
    Keep,
}

/// What stands for the bytes of a page.
pub fn hash(bytes: &[u8]) -> String {
    (Sha256::digest(bytes).iter())
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The hash of the file at `path`; none where nothing is.
fn held(path: &Path) -> Result<Option<String>, Error> {
    match pages::read(path) {
        Ok((_, bytes)) => Ok(Some(hash(&bytes))),
        Err(error) if is_gone(&error) => Ok(None),
        // A folder, a link: something, and no version of the page.
        Err(_) if fs::symlink_metadata(path).is_ok_and(|it| !it.is_file()) => {
            Ok(Some(String::new()))
        }
        Err(error) => Err(failed(format!("{}: {error}", path.display()))),
    }
}

fn wrong(path: &Path) -> impl Fn(io::Error) -> Error + '_ {
    move |error| failed(format!("{}: {error}", path.display()))
}

/// Gives the file `from` the name `to`, unless something has it: false.
fn link(from: &Path, to: &Path) -> Result<bool, Error> {
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder).map_err(wrong(folder))?;
    }
    match fs::hard_link(from, to) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(is_same(from, to)),
        Err(error) => Err(failed(format!("{}: {error}", to.display()))),
    }
}

/// Moves the file `from` to `to`, unless something is there: false.
fn put(from: &Path, to: &Path) -> Result<bool, Error> {
    let is_put = link(from, to)?;
    if is_put {
        at("linked back");
        remove(from).map_err(wrong(from))?;
    }
    Ok(is_put)
}

/// Whether both are names of one file.
fn is_same(one: &Path, other: &Path) -> bool {
    same_file::is_same_file(one, other).unwrap_or(false)
}

/// Moves the file `from` to `to`, where nothing else puts files.
fn take(from: &Path, to: &Path) -> Result<bool, Error> {
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder).map_err(wrong(folder))?;
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(true),
        Err(error) if is_gone(&error) => Ok(false),
        Err(error) => Err(failed(format!("{}: {error}", from.display()))),
    }
}

fn read_json<T: serde::de::DeserializeOwned>(file: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = (fs::read_dir(folder).into_iter().flatten().flatten())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

impl Operation {
    pub(super) fn paths(&self) -> Vec<String> {
        self.files.iter().map(|step| step.path.clone()).collect()
    }

    /// Refuses when HEAD no longer has of a file what it had at the start,
    /// unless it has what is to be committed.
    pub(super) fn is_on(
        &self,
        head: &BTreeMap<String, Blob>,
        after: &BTreeMap<String, Blob>,
    ) -> Result<(), Error> {
        let moved = (self.files.iter()).find(|step| {
            let now = head.get(&step.path);
            now != step.head.as_ref() && now != after.get(&step.path)
        });
        match moved {
            None => Ok(()),
            Some(step) => Err(Error::new(
                EDITED,
                format!("{} was committed by another meanwhile", step.path),
            )),
        }
    }
}

impl Turn {
    fn writing(&self, operation: &Operation) -> PathBuf {
        self.dir.join("writing").join(&operation.id)
    }

    /// The files an operation is to commit, or none without one.
    pub(super) fn new_files(&self) -> Option<PathBuf> {
        let operation = self.journal.operation.as_ref()?;
        Some(self.writing(operation).join("new"))
    }

    /// Makes the copies that `writes` would commit. Refuses a file with
    /// anybody's uncommitted change, unless it `settles` a stopped operation.
    pub fn plan(&mut self, root: &Path, writes: &[Write], settles: bool) -> Result<(), Error> {
        let paths: Vec<String> = writes.iter().map(|write| write.path.clone()).collect();
        for write in writes {
            self.is_plain(root, &write.path)?;
        }
        if !settles {
            self.refuse_stopped(&paths)?;
            self.refuse_uncommitted(root, writes)?;
        }
        self.copy(&paths)?;
        let copies = self.copies();
        for write in writes {
            let copy = copies.join(&write.path);
            let mode = fs::symlink_metadata(&copy).map(|it| it.permissions()).ok();
            remove(&copy).map_err(wrong(&copy))?;
            if let Some(new) = &write.new {
                if let Some(folder) = copy.parent() {
                    fs::create_dir_all(folder).map_err(wrong(folder))?;
                }
                super::write(&copy, new).map_err(wrong(&copy))?;
                if let Some(mode) = mode {
                    fs::set_permissions(&copy, mode).map_err(wrong(&copy))?;
                }
            }
        }
        Ok(())
    }

    /// A page is a file in folders: a link may lead out of the brain.
    fn is_plain(&self, root: &Path, path: &str) -> Result<(), Error> {
        let mut at = root.to_owned();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            at.push(part);
            let is_last = parts.peek().is_none();
            let found = match fs::symlink_metadata(&at) {
                Ok(found) => found,
                Err(error) if is_gone(&error) => return Ok(()),
                Err(error) => return Err(wrong(&at)(error)),
            };
            if !(if is_last {
                found.is_file()
            } else {
                found.is_dir()
            }) {
                let what = if is_last { "file" } else { "folder" };
                let message = format!("{} is no plain {what}; nothing was changed", at.display());
                return Err(Error::new("bad_request", message));
            }
        }
        Ok(())
    }

    fn refuse_uncommitted(&self, root: &Path, writes: &[Write]) -> Result<(), Error> {
        let known = self.repo.of_head(&self.of_repos(writes))?;
        // Git says of a path it never had that it is a mistake.
        let asked: Vec<String> = (writes.iter())
            .filter(|write| write.old.is_some() || known.contains_key(&self.of_repo(&write.path)))
            .map(|write| write.path.clone())
            .collect();
        let mut found = match asked.is_empty() {
            true => Vec::new(),
            false => changed(&self.repo, root, Some(&asked))?.files,
        };
        // A new page's name may be staged, and the file gone.
        let staged = self
            .repo
            .entries(&self.repo.index, &self.of_repos(writes))?;
        found.extend(
            (writes.iter())
                .filter(|write| !asked.contains(&write.path))
                .filter(|write| {
                    let path = self.of_repo(&write.path);
                    staged.held.contains_key(&path) || staged.unmerged.contains(&path)
                })
                .map(|write| write.path.clone()),
        );
        match found.is_empty() {
            true => Ok(()),
            false => Err(Error::new(
                EDITED,
                format!(
                    "{} has a change that is not committed, which may be another's; nothing was \
                     changed. Try again once it is committed",
                    found.join(", ")
                ),
            )),
        }
    }

    fn of_repos(&self, writes: &[Write]) -> Vec<String> {
        (writes.iter())
            .map(|write| self.of_repo(&write.path))
            .collect()
    }

    /// Puts the planned `writes` in place and commits them. None when that
    /// makes no commit: the files are as HEAD has them.
    pub fn write(&mut self, message: &str, writes: &[Write]) -> Result<Option<Made>, Error> {
        let head = self.repo.of_head(&self.of_repos(writes))?;
        let files = (writes.iter())
            .map(|write| {
                let path = self.of_repo(&write.path);
                let is_edit = write.old.is_some()
                    && write.old != write.new
                    && write.old != self.repo.file_of_head(&path)?;
                Ok(Step {
                    old: write.old.as_deref().map(hash),
                    new: write.new.as_deref().map(hash),
                    head: head.get(&path).cloned(),
                    is_edit,
                    path,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let operation = Operation {
            id: format!("{}-{}", crate::expiry::today(), &token()[..12]),
            message: message.to_owned(),
            files,
            is_undone: false,
        };
        let place = self.writing(&operation);
        fs::create_dir_all(place.join("old")).map_err(wrong(&place))?;
        let copies = self.scratch.join("files");
        fs::rename(&copies, place.join("new")).map_err(wrong(&copies))?;
        (serde_json::to_vec(&operation).map_err(io::Error::from))
            .and_then(|text| write(&place.join("old/operation"), &text))
            .and_then(|()| sync_all(&place))
            .and_then(|()| sync_folder(&self.dir.join("writing")))
            .and_then(|()| sync_folder(&self.dir))
            .map_err(wrong(&place))?;
        at("planned");
        self.journal.operation = Some(operation.clone());
        self.commit_files(message, &operation.paths())
    }

    /// Puts every file of the operation in its place, those that are there
    /// already left out.
    pub(super) fn place(&self) -> Result<(), Error> {
        let Some(operation) = &self.journal.operation else {
            return Ok(());
        };
        let place = self.writing(operation);
        let mut folders = BTreeSet::new();
        for step in &operation.files {
            let page = self.repo.top.join(&step.path);
            let kept = place.join("old/files").join(&step.path);
            let edited = |what: &str| Error::new(EDITED, format!("{} {what} meanwhile", step.path));
            if let Some(old) = &step.old {
                let mut taken = held(&kept)?;
                if taken.is_none() {
                    if step.new.is_some() && held(&page)? == step.new {
                        continue;
                    }
                    if !take(&page, &kept)? {
                        return Err(edited("was deleted"));
                    }
                    at("taken");
                    taken = held(&kept)?;
                }
                if taken.as_ref() != Some(old) {
                    return Err(edited("was edited"));
                }
            }
            let now = held(&page)?;
            match &step.new {
                Some(_) if now == step.new => {}
                Some(_) if now.is_none() => {
                    let new = place.join("new").join(&step.path);
                    let placed = place.join("placed").join(&step.path);
                    // It may have been the page, and be open in an editor.
                    let is_placed = held(&placed)?;
                    if is_placed.is_some() && is_placed != step.new {
                        self.save_placed(&place, step)?;
                        at("edit kept");
                    }
                    if held(&place.join("old/undone").join(&step.path))?.is_some() {
                        return Err(edited("was edited"));
                    }
                    if is_placed.is_none() {
                        // A copy, as what is in place may be written to at once.
                        copy_whole(&new, &placed).map_err(wrong(&placed))?;
                    }
                    at("about to be placed");
                    if !link(&placed, &page)? {
                        return Err(edited("was written"));
                    }
                }
                None if now.is_none() => {}
                _ => return Err(edited("was written")),
            }
            at("placed");
            folders.extend(page.parent().map(Path::to_owned));
            folders.extend(kept.parent().map(Path::to_owned));
        }
        for folder in folders.iter().filter(|folder| folder.exists()) {
            sync_folder(folder).map_err(wrong(folder))?;
        }
        Ok(())
    }

    /// A file put in place that is no longer the page may be open in an editor,
    /// and `placed/` has its last name: it goes to the kept ones.
    fn save_placed(&self, place: &Path, step: &Step) -> Result<(), Error> {
        let placed = place.join("placed").join(&step.path);
        if !is_same(&placed, &self.repo.top.join(&step.path)) {
            take(&placed, &place.join("old/undone").join(&step.path))?;
        }
        Ok(())
    }

    /// Puts back what [`Turn::place`] moved. What others have put in a
    /// page's place meanwhile stays, and the old file is kept.
    pub(super) fn unplace(&mut self) -> Result<(), Error> {
        let Some(operation) = &mut self.journal.operation else {
            return Ok(());
        };
        operation.is_undone = true;
        let operation = operation.clone();
        self.note(State::Taking)?;
        at("undoing");
        let place = self.writing(&operation);
        for step in operation.files.iter().rev() {
            let page = self.repo.top.join(&step.path);
            let kept = place.join("old/files").join(&step.path);
            let undone = place.join("old/undone").join(&step.path);
            let placed = place.join("placed").join(&step.path);
            let is_taken = held(&kept)?.is_some();
            if is_same(&placed, &page)
                && held(&page)? == step.new
                && take(&page, &undone)?
                && held(&undone)? != step.new
            {
                // Saved into in that moment, so it is somebody's page now.
                put(&undone, &page)?;
            }
            at("cleared");
            if is_taken {
                put(&kept, &page)?;
            }
            if step.old.is_none() {
                self.drop_empty(&page);
            }
            at("put back");
        }
        Ok(())
    }

    /// Removes the folders `page` was the last file in, up to the brain's own.
    fn drop_empty(&self, page: &Path) {
        let top = self.repo.top.join(&self.repo.prefix);
        for folder in page.ancestors().skip(1) {
            let is_in = folder != top && folder.starts_with(&top) && folder != self.repo.top;
            if !is_in || fs::remove_dir(folder).is_err() {
                return;
            }
        }
    }

    /// Puts away what operations that are over have left: the old files are
    /// kept, and the rest goes.
    pub(super) fn close(&self) -> Result<(), Error> {
        let writing = self.dir.join("writing");
        for id in names_in(&writing) {
            if (self.journal.operation.as_ref()).is_some_and(|it| it.id == id) {
                continue;
            }
            let place = writing.join(&id);
            if let Some(operation) = read_json::<Operation>(&place.join("old/operation")) {
                for step in operation.files.iter().filter(|step| step.new.is_none()) {
                    self.drop_empty(&self.repo.top.join(&step.path));
                }
            }
            self.keep(&place, &id)?;
        }
        Ok(())
    }

    fn keep(&self, place: &Path, id: &str) -> Result<(), Error> {
        let (old, kept) = (place.join("old"), self.dir.join("kept"));
        if let Some(operation) = read_json::<Operation>(&old.join("operation")) {
            for step in &operation.files {
                self.save_placed(place, step)?;
            }
        }
        if old.join("files").exists() || old.join("undone").exists() {
            (fs::create_dir_all(&kept))
                .and_then(|()| fs::rename(&old, kept.join(id)))
                .and_then(|()| sync_folder(&kept))
                .map_err(wrong(&old))?;
        }
        at("kept");
        fs::remove_dir_all(place).map_err(wrong(place))
    }

    /// Finishes the operation the journal names, or stops it, and says which.
    pub(super) fn resume(&mut self) -> Result<Option<String>, Error> {
        let Some(operation) = self.journal.operation.clone() else {
            return Ok(None);
        };
        let names = self.of_brain(&operation).join(", ");
        if !self.writing(&operation).exists() {
            // Stopped, and the journal was not told yet.
            self.release()?;
            return Ok(None);
        }
        if operation.is_undone {
            self.unplace()?;
            self.release()?;
            self.close()?;
            return Ok(Some(format!(
                "a write to {names} was refused and interrupted; its files are as they were"
            )));
        }
        match self.run(&operation.message, &operation.paths()) {
            Ok(made) => {
                self.close()?;
                let commit =
                    made.map_or_else(String::new, |made| format!(": commit {}", made.commit));
                Ok(Some(format!(
                    "a write to {names} was interrupted, and is finished now{commit}"
                )))
            }
            Err(error) if [EDITED, "staged_otherwise"].contains(&error.code.as_str()) => {
                self.stop(&operation, &error.message).map(Some)
            }
            Err(error) if error.code == "commit_unfinished" => Err(error),
            Err(error) => Err(unfinished(format!(
                "a write to {names} was interrupted and is not finished yet: {}",
                error.message
            ))),
        }
    }

    /// A refused operation's files go back; when they cannot, it stops.
    pub(super) fn refuse(&mut self, error: Error) -> Error {
        let Some(operation) = self.journal.operation.clone() else {
            return match self.release() {
                Ok(()) => error,
                Err(left) => left,
            };
        };
        let over = self.unplace().and_then(|()| self.release());
        match over.and_then(|()| self.close()) {
            Ok(()) => Error::new(
                &error.code,
                format!("{}; nothing was committed or changed", error.message),
            ),
            Err(left) => unfinished(format!(
                "{}, and the files of {} are not all back yet ({})",
                error.message,
                self.of_brain(&operation).join(", "),
                left.message
            )),
        }
    }

    fn of_brain(&self, operation: &Operation) -> Vec<String> {
        (operation.files.iter())
            .map(|step| step.path[self.repo.prefix.len()..].to_owned())
            .collect()
    }

    fn stop(&mut self, operation: &Operation, why: &str) -> Result<String, Error> {
        let stopped = Stopped {
            id: operation.id.clone(),
            paths: self.of_brain(operation),
            message: operation.message.clone(),
            why: why.to_owned(),
        };
        let (place, all) = (self.writing(operation), self.dir.join("stopped"));
        (serde_json::to_vec(&stopped).map_err(io::Error::from))
            .and_then(|text| write(&place.join("stopped"), &text))
            .and_then(|()| fs::create_dir_all(&all))
            .and_then(|()| sync_folder(&place))
            .and_then(|()| fs::rename(&place, all.join(&operation.id)))
            .and_then(|()| sync_folder(&all))
            .map_err(wrong(&place))?;
        at("stopped");
        self.release()?;
        Ok(stopped.told())
    }

    pub fn stopped(&self) -> Vec<Stopped> {
        stopped(&self.dir)
    }

    pub(super) fn refuse_stopped(&self, paths: &[String]) -> Result<(), Error> {
        let found = (self.stopped().into_iter())
            .find(|stopped| stopped.paths.iter().any(|path| paths.contains(path)));
        match found {
            None => Ok(()),
            Some(stopped) => Err(Error::new(STOPPED, stopped.told())),
        }
    }

    /// What settling the stopped operation `id` so writes; none when that is
    /// to leave the files as they are.
    pub fn settling(&self, id: &str, how: Settle) -> Result<Option<Vec<Write>>, Error> {
        let place = self.dir.join("stopped").join(id);
        let operation: Operation = (names_in(&self.dir.join("stopped")).iter())
            .any(|known| known == id)
            .then(|| read_json(&place.join("old/operation")))
            .flatten()
            .ok_or_else(|| {
                Error::new(
                    "unknown_write",
                    format!("no write {id} was stopped; brain kept lists them"),
                )
            })?;
        if how == Settle::Keep {
            return Ok(None);
        }
        let bytes = |file: &Path| match pages::read(file) {
            Ok((_, bytes)) => Ok(Some(bytes)),
            Err(error) if is_gone(&error) => Ok(None),
            Err(error) => Err(wrong(file)(error)),
        };
        let mut writes = Vec::new();
        for step in &operation.files {
            let old = bytes(&self.repo.top.join(&step.path))?;
            let head = self.repo.file_of_head(&step.path)?;
            let new = match how {
                Settle::Undo => head.clone(),
                _ => bytes(&place.join("new").join(&step.path))?,
            };
            if old != new || head != new {
                writes.push(Write {
                    path: step.path[self.repo.prefix.len()..].to_owned(),
                    old,
                    new,
                });
            }
        }
        Ok(Some(writes))
    }

    /// Marks the stopped operation that this turn `settles`, if any, in the
    /// turn that did it: no other comes between.
    pub fn mark_settled(&self) -> Result<(), Error> {
        match &self.settles {
            Some(id) => self.settled(id, false),
            None => Ok(()),
        }
    }

    /// The stopped operation `id` is settled, with its files as they are: a
    /// page that is gone has its own last file again if `is_left`.
    pub fn settled(&self, id: &str, is_left: bool) -> Result<(), Error> {
        let place = self.dir.join("stopped").join(id);
        if is_left && let Some(operation) = read_json::<Operation>(&place.join("old/operation")) {
            for step in &operation.files {
                let kept = place.join("old/files").join(&step.path);
                if held(&kept)?.is_some() {
                    put(&kept, &self.repo.top.join(&step.path))?;
                }
            }
        }
        self.keep(&place, id)
    }

    pub fn kept(&self) -> Result<Vec<Kept>, Error> {
        kept(&self.dir, &self.repo.prefix)
    }

    /// Removes the kept files that are as they were committed, or the one
    /// edit that `edit` names, if it is still what was shown by that name.
    pub fn clear(&self, edit: Option<&str>) -> Result<Cleared, Error> {
        let mut cleared = Cleared::default();
        let asked = (self.kept()?.into_iter()).filter(|kept| match edit {
            Some(id) => kept.id == id,
            None => !kept.is_edit,
        });
        let asked: Vec<Kept> = asked.collect();
        if let Some(kept) = asked.iter().find(|kept| kept.is_stopped) {
            let message = format!("the write to {} is stopped; settle it first", kept.path);
            return Err(Error::new(STOPPED, message));
        }
        for kept in asked {
            let was = &kept.hash;
            // Whoever looks for it by name finds nothing, and then it is
            // compared: only a program that has it open could still save.
            let is_aside = kept.file.extension().is_some_and(|it| it == ASIDE);
            let aside = match is_aside {
                true => kept.file.clone(),
                false => with_aside(&kept.file),
            };
            if !is_aside && !take(&kept.file, &aside)? {
                continue;
            }
            at("aside");
            if held(&aside)?.as_ref() != Some(was) {
                if !is_aside {
                    put(&aside, &kept.file)?;
                }
                cleared.stayed.push(kept.path);
                continue;
            }
            remove(&aside).map_err(wrong(&aside))?;
            cleared.files += 1;
            cleared.bytes += kept.bytes;
            self.drop_kept(&kept.file);
        }
        Ok(cleared)
    }

    /// Removes the folders that held only `file`, and its operation's own
    /// when nothing else is kept of that.
    fn drop_kept(&self, file: &Path) {
        let all = self.dir.join("kept");
        for folder in file.ancestors().skip(1) {
            if folder.parent() != Some(&all) {
                if fs::remove_dir(folder).is_err() {
                    return;
                }
                continue;
            }
            if !["files", "undone"]
                .iter()
                .any(|it| folder.join(it).exists())
            {
                let _ = fs::remove_dir_all(folder);
            }
            return;
        }
    }
}

/// A kept file on its way out has this after its name.
const ASIDE: &str = "clearing";

fn with_aside(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".");
    name.push(ASIDE);
    name.into()
}

#[derive(Debug, Default)]
pub struct Cleared {
    pub files: usize,
    pub bytes: u64,
    /// Saved into meanwhile, so they are kept.
    pub stayed: Vec<String>,
}

impl Stopped {
    pub fn told(&self) -> String {
        format!(
            "a write to {} (\"{}\") was interrupted, and then {}. Every version is kept, and \
             these files are not written to until it is settled: brain settle {} --finish, \
             --undo or --keep",
            self.paths.join(", "),
            self.message.lines().next().unwrap_or_default(),
            self.why,
            quoted(&self.id)
        )
    }
}

pub(super) fn stopped(dir: &Path) -> Vec<Stopped> {
    let all = dir.join("stopped");
    (names_in(&all).iter())
        .filter_map(|id| read_json(&all.join(id).join("stopped")))
        .collect()
}

pub(super) fn kept(dir: &Path, prefix: &str) -> Result<Vec<Kept>, Error> {
    let mut found = Vec::new();
    let (over, stopped) = (dir.join("kept"), dir.join("stopped"));
    let places = (names_in(&over)
        .into_iter()
        .map(|id| (over.join(&id), id, false)))
    .chain((names_in(&stopped).into_iter()).map(|id| (stopped.join(&id).join("old"), id, true)));
    for (place, id, is_stopped) in places {
        let Some(operation) = read_json::<Operation>(&place.join("operation")) else {
            continue;
        };
        for (number, step) in operation.files.iter().enumerate() {
            for (folder, mark, was) in [("files", "", &step.old), ("undone", "u", &step.new)] {
                let file = place.join(folder).join(&step.path);
                for file in [with_aside(&file), file] {
                    let Some(now) = held(&file)? else { continue };
                    let is_edit = folder == "files" && step.is_edit || Some(&now) != was.as_ref();
                    // The others are still the operation's.
                    if is_stopped && !is_edit {
                        continue;
                    }
                    let start = now.get(..12).unwrap_or("no-text");
                    let hash = if is_edit {
                        format!("-{start}")
                    } else {
                        String::new()
                    };
                    found.push(Kept {
                        id: format!("{id}.{number}{mark}{hash}"),
                        path: step.path[prefix.len()..].to_owned(),
                        bytes: fs::symlink_metadata(&file).map_or(0, |it| it.len()),
                        is_edit,
                        is_stopped,
                        file,
                        hash: now,
                    });
                }
            }
        }
    }
    Ok(found)
}

/// Copies a file so that `to` is never there in part, and is on the disk.
fn copy_whole(from: &Path, to: &Path) -> io::Result<()> {
    let folder = to.parent().unwrap_or(to);
    fs::create_dir_all(folder)?;
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    remove(&part)?;
    fs::copy(from, &part)?;
    File::open(&part)?.sync_all()?;
    fs::rename(&part, to)?;
    sync_folder(folder)
}

/// Puts a folder and all in it on the disk.
fn sync_all(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let found = fs::symlink_metadata(&path)?;
        if found.is_dir() {
            sync_all(&path)?;
        } else if found.is_file() {
            File::open(&path)?.sync_all()?;
        }
    }
    sync_folder(folder)
}
