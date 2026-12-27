//! A copy of everything one server's desks hold, in a folder of the user's,
//! and a desk made from it on another machine:
//!
//! ```text
//! ahjo-desk           whose backup it is, written first
//! backup.json         what the last whole one holds, written last
//! records-HASH.sqlite the database it names
//! media/ab/ab12...    every file an ask showed or an answer brought, by hash
//! ```
//!
//! Only what `backup.json` names counts, so one that is cut short leaves the
//! one before it, or none. Media is added, never changed: the next backup to
//! the folder copies only what is new.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use ahjo_core::Error;
use ahjo_desk_model::{Answer, Copied, Posted};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::copies::{NEAR, PART, is_hash, place, put, read, synced, written};
use crate::old::Came;
use crate::store::{FILE, SCHEMA, Store, failed};
use crate::{Copies, Patient, store, stored};

const OWNER: &str = "ahjo-desk";
const WHOLE: &str = "backup.json";
const VERSION: u32 = 1;

/// Whose records are backed up, and the settings that go with them.
#[derive(Clone, Debug)]
pub struct Source {
    /// The server's own id: a folder holds one server's backups.
    pub id: String,
    /// What its instance is called.
    pub instance: String,
    /// The text of the instance's file.
    pub settings: String,
}

/// What a backup holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backed {
    version: u32,
    /// When its records were copied.
    pub at: String,
    pub instance: String,
    pub settings: String,
    /// The SHA-256 of the database.
    records: String,
    /// How many different files it holds.
    pub files: usize,
    /// How many of them were not in the folder before.
    #[serde(skip)]
    pub copied: usize,
    /// What its asks name and it does not hold.
    pub lacks: Vec<Lack>,
}

/// A file that could not be copied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lack {
    /// The ask it was shown by, or came in answer to.
    pub ask: String,
    pub name: String,
    pub why: String,
}

impl Store {
    /// Backs everything up in `folder`, made if it is not there, while the
    /// desk goes on. It holds each write that was answered before this
    /// began. Once `is_over`, it stops between two files and none is made.
    pub fn back_up(
        &self,
        copies: &Copies,
        source: &Source,
        folder: &Path,
        is_over: &AtomicBool,
    ) -> Result<Backed, Error> {
        let said = |error: io::Error| at(folder, error);
        own(folder, &source.id)?;
        // The desk's own is not held up by a slow disk.
        let from = self.beside()?;
        let part = NamedTempFile::with_prefix_in(PART, folder).map_err(said)?;
        let now = jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S+00:00");
        let mut records = Connection::open(part.path()).map_err(failed)?;
        let copying = Backup::new(&from, &mut records).map_err(failed)?;
        if copying.step(-1).map_err(failed)? != StepResult::Done {
            return Err(Error::new("store_failed", "The records could not be read"));
        }
        drop(copying);
        // One file, with nothing beside it.
        (records.pragma_update(None, "journal_mode", "DELETE")).map_err(failed)?;
        is_sound(&records)?;

        let mut held: HashMap<String, Result<(), String>> = HashMap::new();
        let (mut lacks, mut copied) = (Vec::new(), 0);
        let media = folder.join(NEAR);
        for (ask, file) in named(&records)? {
            if is_over.load(Ordering::Relaxed) {
                return Err(Error::new("stopped", "It was stopped before it was whole"));
            }
            let mut copy = || -> Result<Result<(), String>, Error> {
                // Each was whole when it got its name. A restore reads them all.
                let there = fs::metadata(place(&media, &file.hash));
                if there.is_ok_and(|there| there.len() == file.size) {
                    return Ok(Ok(()));
                }
                let mut open = match copies.find(&file.hash) {
                    Ok((_, open)) => open,
                    Err(error) => return Ok(Err(error.message)),
                };
                // A folder that takes no more has no backup in the end.
                if !put(&mut open, &file.hash, &media).map_err(said)? {
                    return Ok(Err("it is not what was posted".into()));
                }
                copied += 1;
                Ok(Ok(()))
            };
            let done = match held.entry(file.hash.clone()) {
                Entry::Occupied(done) => done.into_mut(),
                Entry::Vacant(new) => new.insert(copy()?),
            };
            if let Err(why) = done {
                let (name, why) = (file.name, why.clone());
                lacks.push(Lack { ask, name, why });
            }
        }
        drop(records);

        let hash = read(&mut File::open(part.path()).map_err(said)?, &mut io::sink());
        let backed = Backed {
            version: VERSION,
            at: now.to_string(),
            instance: source.instance.clone(),
            settings: source.settings.clone(),
            records: hash.map_err(said)?,
            files: held.values().filter(|done| done.is_ok()).count(),
            copied,
            lacks,
        };
        part.as_file().sync_all().map_err(said)?;
        let records = folder.join(backed.records());
        part.persist(&records).map_err(|error| said(error.error))?;
        synced(folder).map_err(said)?;
        let text = serde_json::to_vec_pretty(&backed).map_err(failed)?;
        written(&folder.join(WHOLE), &text).map_err(said)?;
        clear(folder, &backed).map_err(said)?;
        Ok(backed)
    }

    /// Clears away the copies that came more than a day ago and that no
    /// round or answer of any desk names, sent or stored, and says how many. Those that were
    /// there before the first record stay: new records may stand beside the
    /// copies of lost ones, whose database may yet be found.
    pub fn clear_unnamed(&self, copies: &Copies) -> Result<usize, Error> {
        // The desk goes on meanwhile, as when it is backed up.
        let records = self.beside()?;
        let first: Option<String> = records
            .query_row("SELECT min(at) FROM record", [], |row| row.get(0))
            .map_err(failed)?;
        let Some(first) = first else {
            return Ok(0);
        };
        let first: jiff::Timestamp = first.parse().map_err(failed)?;
        let named = named(&records)?;
        let named = named.into_iter().map(|(_, file)| file.hash).collect();
        copies.clear(&named, first.into())
    }

    /// A connection of its own, which only reads.
    fn beside(&self) -> Result<Connection, Error> {
        let path = self.db().path().map(PathBuf::from).unwrap_or_default();
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(failed)
    }
}

impl Backed {
    /// The file in the data folder with the settings a restored desk had.
    pub const SETTINGS: &str = "restored-settings.toml";

    /// The last whole backup in `folder`.
    pub fn open(folder: &Path) -> Result<Backed, Error> {
        let none = |why: String| Error::new("no_backup", format!("{}: {why}", folder.display()));
        let text = fs::read(folder.join(WHOLE)).map_err(|error| {
            none(match error.kind() {
                io::ErrorKind::NotFound if folder.join(OWNER).exists() => {
                    "the backup in it never finished".into()
                }
                io::ErrorKind::NotFound => "there is no backup of a desk in it".into(),
                _ => error.to_string(),
            })
        })?;
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }
        let Version { version } =
            serde_json::from_slice(&text).map_err(|error| none(error.to_string()))?;
        if version > VERSION {
            return Err(newer(folder));
        }
        serde_json::from_slice(&text).map_err(|error| none(error.to_string()))
    }

    /// Makes a desk of it in the data folder `data`, which no server may be
    /// using, with the settings it had beside it ([`Backed::SETTINGS`]), and
    /// says which files it lacks. Refused where a desk has asks already.
    pub fn restore(&self, folder: &Path, data: &Path) -> Result<Vec<Lack>, Error> {
        is_free(data)?;
        let records = folder.join(self.records());
        let mut part = NamedTempFile::with_prefix_in(PART, data).map_err(|e| at(data, e))?;
        let mut from = File::open(&records).map_err(|error| at(&records, error))?;
        let hash = read(&mut from, &mut part).map_err(|error| at(&records, error))?;
        let bad = |why: &str| Error::new("bad_backup", format!("{}: {why}", records.display()));
        if hash != self.records {
            return Err(bad("it is not what was backed up"));
        }
        let db = Connection::open(part.path()).map_err(failed)?;
        let schema: i64 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(failed)?;
        if schema > SCHEMA {
            return Err(newer(folder));
        }
        is_sound(&db)?;

        let copies = Copies::open(data, None)?;
        let mut lacks = Vec::new();
        let mut held: HashMap<String, Result<(), String>> = HashMap::new();
        for (ask, file) in named(&db)? {
            let copy = || {
                let from =
                    File::open(place(&folder.join(NEAR), &file.hash)).map_err(
                        |error| match error.kind() {
                            io::ErrorKind::NotFound => "the backup does not hold it".to_owned(),
                            _ => error.to_string(),
                        },
                    )?;
                let mut coming = (copies.receive(Some(&file.hash))).map_err(|e| e.message)?;
                io::copy(&mut Patient(from), &mut coming).map_err(|error| error.to_string())?;
                coming.finish().map(drop).map_err(|error| error.message)
            };
            if let Err(why) = held.entry(file.hash.clone()).or_insert_with(copy) {
                let (name, why) = (file.name, why.clone());
                lacks.push(Lack { ask, name, why });
            }
        }
        drop(db);
        let settings = data.join(Backed::SETTINGS);
        written(&settings, self.settings.as_bytes()).map_err(|error| at(&settings, error))?;
        // Last: until now there is no desk here.
        for beside in ["", "-wal", "-shm"] {
            match fs::remove_file(data.join(format!("{FILE}{beside}"))) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(at(data, error));
                }
                _ => {}
            }
        }
        part.as_file().sync_all().map_err(|error| at(data, error))?;
        part.persist(data.join(FILE))
            .map_err(|e| at(data, e.error))?;
        synced(data).map_err(|error| at(data, error))?;
        Ok(lacks)
    }

    fn records(&self) -> String {
        format!("records-{}.sqlite", self.records)
    }
}

/// Takes `folder` for the backups of `id`, if it is empty or theirs.
fn own(folder: &Path, id: &str) -> Result<(), Error> {
    let said = |error: io::Error| at(folder, error);
    let taken = |why: &str| {
        let why = format!("{} {why}: name a folder of its own", folder.display());
        Err(Error::new("not_for_backup", why))
    };
    fs::create_dir_all(folder).map_err(said)?;
    match fs::read_to_string(folder.join(OWNER)) {
        Ok(owner) if owner == id => Ok(()),
        Ok(_) => taken("holds another desk's backup"),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(said(error)),
        Err(_) => {
            for entry in fs::read_dir(folder).map_err(said)? {
                let name = entry.map_err(said)?.file_name();
                // One cut short before it had its name left only this.
                if !name.to_string_lossy().starts_with(PART) {
                    return taken("holds something else");
                }
            }
            written(&folder.join(OWNER), id.as_bytes()).map_err(said)
        }
    }
}

/// Refuses a data folder whose desk has asks. One a server only made, with
/// none, is as good as new.
fn is_free(data: &Path) -> Result<(), Error> {
    let path = data.join(FILE);
    if !path.exists() {
        return Ok(());
    }
    let taken = |why: String| {
        let why = format!("{} {why}: nothing is written over it", path.display());
        Error::new("desk_exists", why)
    };
    let asks = Connection::open(&path)
        .and_then(|db| db.query_row("SELECT count(*) FROM ask", [], |row| row.get::<_, i64>(0)));
    match asks {
        Ok(0) => Ok(()),
        Ok(asks) => Err(taken(format!("holds a desk with {asks} asks"))),
        Err(error) => Err(taken(format!("cannot be read ({error})"))),
    }
}

/// Every file the asks in `db` name, with the ask's id.
fn named(db: &Connection) -> Result<Vec<(String, Copied)>, Error> {
    let mut found = db
        .prepare(
            "SELECT desk.prefix || ask.number, kind, content FROM record \
             JOIN ask ON ask.id = record.ask JOIN desk ON desk.id = record.desk \
             WHERE kind IN ('posted', 'answered', 'imported') ORDER BY record.desk, change",
        )
        .map_err(failed)?;
    let mut rows = found.query([]).map_err(failed)?;
    let mut files = Vec::new();
    while let Some(row) = rows.next().map_err(failed)? {
        let ask: String = row.get(0).map_err(failed)?;
        let content: String = row.get(2).map_err(failed)?;
        let unread = |error| Error::new("store_failed", format!("{ask} does not read: {error}"));
        let shown = |posted: &Posted| -> Vec<Copied> {
            (posted.all_media())
                .flat_map(|media| media.files.clone())
                .collect()
        };
        let own: Vec<Copied> = match row.get::<_, String>(1).map_err(failed)?.as_str() {
            "posted" => shown(&serde_json::from_str(&content).map_err(unread)?),
            "imported" => {
                let came: Came = serde_json::from_str(&content).map_err(unread)?;
                let answers = came.rounds.iter().filter_map(|round| round.answer.as_ref());
                let mut files: Vec<Copied> = answers
                    .flat_map(|answer| answer.attachments.clone())
                    .collect();
                files.extend(came.rounds.iter().flat_map(|round| shown(&round.posted)));
                // What came with an answer that no round here could take.
                let is_new = |file: &&Copied| files.iter().all(|it| it.hash != file.hash);
                let others: Vec<Copied> = came.files.values().filter(is_new).cloned().collect();
                files.extend(others);
                files
            }
            _ => {
                let answer: Answer = serde_json::from_str(&content).map_err(unread)?;
                answer.attachments
            }
        };
        files.extend(own.into_iter().map(|file| (ask.clone(), file)));
    }
    files.extend(stored::attached(db)?);
    Ok(files)
}

fn is_sound(db: &Connection) -> Result<(), Error> {
    let said: String = db
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(failed)?;
    match &*said {
        "ok" => Ok(()),
        wrong => Err(store::failed(format!("the records are damaged: {wrong}"))),
    }
}

/// Removes the databases of earlier backups, and what one cut short left.
fn clear(folder: &Path, backed: &Backed) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let hash = (name.strip_prefix("records-")).and_then(|name| name.strip_suffix(".sqlite"));
        let is_old = hash.is_some_and(|hash| is_hash(hash) && hash != backed.records);
        if is_old || name.starts_with(PART) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn newer(folder: &Path) -> Error {
    let why = format!(
        "{} was written by a newer Ahjo Desk; update this one",
        folder.display()
    );
    Error::new("newer_data", why)
}

fn at(path: &Path, error: io::Error) -> Error {
    Error::new("store_failed", format!("{}: {error}", path.display()))
}
