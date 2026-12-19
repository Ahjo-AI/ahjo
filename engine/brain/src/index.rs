//! The words of every page, in one SQLite file. All of it is worked out from
//! the pages, so it is made again whenever it is missing, damaged or of
//! another format, and a page is found in it as soon as it is written.
//!
//! The archive has tables of its own: its words must not change what a word
//! counts for in the pages that hold.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use ahjo_core::Error;
use rusqlite::{Connection, ErrorCode, OpenFlags, ffi, params};

use crate::folder::Moment;
use crate::front::split;
use crate::page::Page;
use crate::pages;
use crate::search::Partial;
use crate::{Places, sources};

const FILE: &str = "words.sqlite";
/// What `PRAGMA user_version` says of a file this code made. Raise it with
/// any change to what is in the index: the old one is then made again.
const FORMAT: i64 = 1;
/// How many pages are written before searches see them.
const BATCH: usize = 500;
/// A section's row is its page's number, then its place in the page.
const SECTION_BITS: u32 = 20;
/// How old the list of words may be where reading it takes long. It serves
/// misspelt words alone.
const OLD_WORDS: Duration = Duration::from_secs(600);

/// The tables of the pages that hold, or of the archive.
#[derive(Clone, Copy)]
pub struct Tables {
    pub pages: &'static str,
    pub sections: &'static str,
    words: &'static str,
}

const CURRENT: Tables = Tables {
    pages: "page",
    sections: "section",
    words: "page_word",
};
const ARCHIVE: Tables = Tables {
    pages: "old_page",
    sections: "old_section",
    words: "old_page_word",
};

pub fn tables(is_archive: bool) -> Tables {
    match is_archive {
        true => ARCHIVE,
        false => CURRENT,
    }
}

/// The number of the page that a row of `section` is in.
pub fn page_of(row: i64, is_section: bool) -> i64 {
    match is_section {
        true => row >> SECTION_BITS,
        false => row,
    }
}

/// The file, and connections that only read it.
pub struct Db {
    file: PathBuf,
    free: Mutex<Vec<Connection>>,
    /// Set once the file is to be made again: its pages get other numbers,
    /// so what was made of the old one must not read the new.
    is_over: RwLock<bool>,
}

impl Db {
    pub fn read<T>(
        &self,
        run: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        let is_over = self.is_over.read().unwrap_or_else(PoisonError::into_inner);
        if *is_over {
            return Err(rusqlite::Error::SqliteFailure(
                ffi::Error::new(ffi::SQLITE_BUSY),
                Some("the index is being made again; search again".into()),
            ));
        }
        let free = || self.free.lock().unwrap_or_else(PoisonError::into_inner);
        let held = free().pop();
        let db = match held {
            Some(db) => db,
            None => {
                // Never made here: one that is gone is the writer's to make.
                let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
                let db = Connection::open_with_flags(&self.file, flags)?;
                db.execute_batch(
                    "PRAGMA query_only = 1; PRAGMA busy_timeout = 5000; PRAGMA cache_size = -16384;",
                )?;
                db
            }
        };
        let answer = run(&db)?;
        free().push(db);
        Ok(answer)
    }

    /// Whether `error` says that the index must be made again.
    pub fn is_lost(&self, error: &rusqlite::Error) -> bool {
        is_damage(error) || !self.file.exists()
    }

    /// Waits for the searches that are reading, and lets no other begin.
    fn end(&self) {
        *self.is_over.write().unwrap_or_else(PoisonError::into_inner) = true;
        (self.free.lock().unwrap_or_else(PoisonError::into_inner)).clear();
    }
}

/// A word the index holds, and in how many pages.
pub type Word = (Vec<char>, i64);

/// What a search answers from: the index, and the pages it was made of.
pub struct View {
    pub db: Arc<Db>,
    pub moment: Arc<Moment>,
    /// By its number in the index.
    pub pages: Arc<HashMap<i64, Arc<Page>>>,
    pub partial: Option<Partial>,
    words: [Arc<Vec<Word>>; 2],
}

impl View {
    pub fn words(&self, is_archive: bool) -> &[Word] {
        &self.words[usize::from(is_archive)]
    }
}

/// What searches see of the index.
pub struct Index {
    view: RwLock<Result<Arc<View>, String>>,
}

impl Index {
    /// Opens the index of `places`, with what it already holds of `now`, and
    /// what writes the rest. One that cannot be opened fails the searches.
    pub fn open(places: &Places, now: &Arc<Moment>) -> (Arc<Index>, Writer) {
        let index = Arc::new(Index {
            view: RwLock::new(Err("it is not open yet".into())),
        });
        let mut writer = Writer {
            folder: places.index.clone(),
            sources: places.sources.clone(),
            index: index.clone(),
            is_stopped: Arc::default(),
            open: None,
            was_damaged: false,
        };
        if let Err(error) = writer.begin(now) {
            writer.failed(&error);
        }
        (index, writer)
    }

    pub fn view(&self) -> Result<Arc<View>, Error> {
        let view = self.view.read().unwrap_or_else(PoisonError::into_inner);
        (view.clone()).map_err(|why| {
            let message = format!("the search index cannot be used: {why}");
            Error::new("index_failed", message)
        })
    }

    fn set(&self, view: Result<Arc<View>, String>) {
        *self.view.write().unwrap_or_else(PoisonError::into_inner) = view;
    }
}

/// Whether the file itself is at fault, and not the disk or the moment.
fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// What the index holds of one page.
#[derive(Clone)]
struct Held {
    id: i64,
    stamp: String,
    is_archived: bool,
}

struct Open {
    db: Connection,
    readers: Arc<Db>,
    /// By path.
    held: HashMap<String, Held>,
    words: [Arc<Vec<Word>>; 2],
    words_read: Option<(Instant, Duration)>,
}

/// The one writer of the index.
pub struct Writer {
    folder: PathBuf,
    sources: PathBuf,
    index: Arc<Index>,
    open: Option<Open>,
    /// The index is being made again because it was damaged.
    was_damaged: bool,
    /// Set to leave the rest for the next start.
    pub is_stopped: Arc<AtomicBool>,
}

/// The pages whose text the index lacks, and those it must forget.
struct Work {
    write: Vec<(Arc<Page>, String)>,
    forget: Vec<String>,
}

impl Writer {
    /// Opens the file, and shows what it holds of `now`.
    fn begin(&mut self, now: &Arc<Moment>) -> rusqlite::Result<()> {
        if self.open.is_none() {
            let open = match Open::at(&self.folder) {
                Err(error) if is_damage(&error) => {
                    self.damaged();
                    Open::at(&self.folder)?
                }
                open => open?,
            };
            self.open = Some(open);
        }
        let Some(open) = &mut self.open else {
            return Ok(());
        };
        let work = open.work(now);
        open.read_words()?;
        self.show(now, &work.write);
        Ok(())
    }

    /// Makes the index hold the pages of `now`. A file of the index that
    /// turns out to be damaged is made again. False when some of it has to be
    /// tried again.
    pub fn follow(&mut self, root: &Path, now: &Arc<Moment>) -> bool {
        let mut done = self.write(root, now);
        let is_gone = !self.folder.join(FILE).exists();
        if (done.as_ref()).is_err_and(|error| is_gone || is_damage(error)) {
            self.damaged();
            done = self.write(root, now);
        }
        match done {
            Ok(is_all) => {
                self.was_damaged = false;
                is_all
            }
            Err(error) => {
                self.failed(&error);
                true
            }
        }
    }

    /// A search could not use `db`: the next [`follow`](Self::follow) makes
    /// the index again, unless that was done since.
    pub fn lost(&mut self, db: &Arc<Db>) {
        if (self.open.as_ref()).is_some_and(|open| Arc::ptr_eq(&open.readers, db)) {
            self.damaged();
        }
    }

    fn damaged(&mut self) {
        eprintln!(
            "ahjo: the brain's search index {} was damaged or deleted; it is being made again",
            self.folder.join(FILE).display()
        );
        self.forget();
        self.was_damaged = true;
    }

    fn forget(&mut self) {
        self.index.set(Err("it is being made again".into()));
        self.close();
        for end in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(self.folder.join(format!("{FILE}{end}")));
        }
    }

    fn close(&mut self) {
        if let Some(open) = self.open.take() {
            open.readers.end();
        }
    }

    fn failed(&mut self, error: &rusqlite::Error) {
        let why = format!("{}: {error}", self.folder.join(FILE).display());
        eprintln!("ahjo: the brain's search index failed: {why}");
        self.index.set(Err(why));
        self.close();
    }

    /// False when a page could not be read.
    fn write(&mut self, root: &Path, now: &Arc<Moment>) -> rusqlite::Result<bool> {
        if self.open.is_none() {
            self.begin(now)?;
        }
        let Some(open) = &mut self.open else {
            return Ok(true);
        };
        let work = open.work(now);
        let tx = open.db.transaction()?;
        for path in &work.forget {
            if let Some(held) = open.held.remove(path) {
                erase(&tx, &held)?;
                tx.execute("DELETE FROM item WHERE id = ?", [held.id])?;
            }
        }
        tx.commit()?;
        let mut waiting = work.write;
        let mut unread = Vec::new();
        while !waiting.is_empty() {
            let Some(open) = &mut self.open else {
                return Ok(true);
            };
            if self.is_stopped.load(Ordering::Relaxed) {
                return Ok(true);
            }
            let batch: Vec<_> = waiting.drain(..BATCH.min(waiting.len())).collect();
            unread.extend(open.put(root, &self.sources, batch)?);
            if !waiting.is_empty() {
                self.show(now, unread.iter().chain(&waiting));
            }
        }
        if let Some(open) = &mut self.open {
            open.read_words()?;
        }
        self.show(now, &unread);
        Ok(unread.is_empty())
    }

    /// Lets searches see what is written, without the pages `waiting` to be.
    fn show<'a>(
        &self,
        now: &Arc<Moment>,
        waiting: impl IntoIterator<Item = &'a (Arc<Page>, String)>,
    ) {
        let Some(open) = &self.open else {
            return;
        };
        let waiting: HashSet<&str> =
            (waiting.into_iter().map(|(page, _)| page.path.as_str())).collect();
        let left = waiting.len();
        let pages: HashMap<i64, Arc<Page>> = (now.pages.iter())
            .filter(|page| !waiting.contains(page.path.as_str()))
            .filter_map(|page| Some((open.held.get(&page.path)?.id, page.clone())))
            .collect();
        let of = now.pages.iter().count();
        self.index.set(Ok(Arc::new(View {
            db: open.readers.clone(),
            moment: now.clone(),
            pages: Arc::new(pages),
            partial: (left > 0).then_some(Partial {
                done: of - left,
                of,
                was_damaged: self.was_damaged,
            }),
            words: open.words.clone(),
        })));
    }
}

impl Open {
    fn at(folder: &Path) -> rusqlite::Result<Open> {
        std::fs::create_dir_all(folder)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        let file = folder.join(FILE);
        let mut db = Connection::open(&file)?;
        // A crash may lose the last pages written, which are written again.
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;",
        )?;
        let format: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if format != FORMAT {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("index.sql"))?;
            tx.pragma_update(None, "user_version", FORMAT)?;
            tx.commit()?;
        }
        let held = (db.prepare("SELECT place, id, stamp, is_archived FROM item")?)
            .query_map([], |row| {
                let held = Held {
                    id: row.get(1)?,
                    stamp: row.get(2)?,
                    is_archived: row.get(3)?,
                };
                Ok((row.get(0)?, held))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Open {
            db,
            readers: Arc::new(Db {
                file,
                free: Mutex::default(),
                is_over: RwLock::default(),
            }),
            held,
            words: Default::default(),
            words_read: None,
        })
    }

    fn work(&self, now: &Moment) -> Work {
        let mut write = Vec::new();
        let mut there = HashSet::new();
        for (path, stamp, page) in now.files.read() {
            if page.fault.is_some() {
                continue;
            }
            there.insert(path);
            let is_held = (self.held.get(path)).is_some_and(|held| {
                Some(&held.stamp) == stamp.as_ref() && held.is_archived == page.is_archived
            });
            if !is_held {
                write.push((page.clone(), stamp.unwrap_or_default()));
            }
        }
        let forget = (self.held.keys())
            .filter(|path| !there.contains(path.as_str()))
            .cloned()
            .collect();
        Work { write, forget }
    }

    /// Writes the pages of `batch`, and gives back those that did not read.
    fn put(
        &mut self,
        root: &Path,
        store: &Path,
        batch: Vec<(Arc<Page>, String)>,
    ) -> rusqlite::Result<Vec<(Arc<Page>, String)>> {
        let tx = self.db.transaction()?;
        let (mut written, mut unread) = (Vec::new(), Vec::new());
        for (page, stamp) in batch {
            let Ok((_, bytes)) = pages::read(&root.join(&page.path)) else {
                unread.push((page, stamp));
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let body = split(&text).body;
            let before = self.held.get(&page.path);
            if let Some(before) = before {
                erase(&tx, before)?;
            }
            let id = match before {
                Some(before) => {
                    tx.prepare_cached("UPDATE item SET stamp = ?, is_archived = ? WHERE id = ?")?
                        .execute(params![stamp, page.is_archived, before.id])?;
                    before.id
                }
                None => {
                    tx.prepare_cached(
                        "INSERT INTO item (kind, place, stamp, is_archived) VALUES ('page', ?, ?, ?)",
                    )?
                    .execute(params![page.path, stamp, page.is_archived])?;
                    tx.last_insert_rowid()
                }
            };
            let Tables {
                pages, sections, ..
            } = tables(page.is_archived);
            let aliases = page.aliases.join(" ");
            // What is only in the file a source was made from is found too.
            let stored = (page.stored.as_ref()).and_then(|name| sources::text(store, name));
            let whole = match &stored {
                Some(stored) => format!("{body}\n\n{stored}"),
                None => body.to_owned(),
            };
            tx.prepare_cached(&format!(
                "INSERT INTO {pages} (rowid, title, aliases, summary, body) VALUES (?, ?, ?, ?, ?)"
            ))?
            .execute(params![id, page.title, aliases, page.summary, whole])?;
            let mut insert = tx.prepare_cached(&format!(
                "INSERT INTO {sections} (rowid, title, aliases, summary, body, name) \
                 VALUES (?, ?, ?, ?, ?, ?)"
            ))?;
            for (at, (name, text)) in (0..1 << SECTION_BITS).zip(crate::page::sections(body)) {
                let row = (id << SECTION_BITS) | at;
                insert.execute(params![row, page.title, aliases, page.summary, text, name])?;
            }
            let held = Held {
                id,
                stamp: stamp.clone(),
                is_archived: page.is_archived,
            };
            written.push((page.path.clone(), held));
        }
        tx.commit()?;
        self.held.extend(written);
        Ok(unread)
    }

    /// Reads the list of words again, unless that takes long and it is new.
    fn read_words(&mut self) -> rusqlite::Result<()> {
        let is_new = self
            .words_read
            .is_some_and(|(at, took)| took > Duration::from_millis(50) && at.elapsed() < OLD_WORDS);
        if is_new {
            return Ok(());
        }
        let began = Instant::now();
        for (words, tables) in self.words.iter_mut().zip([CURRENT, ARCHIVE]) {
            let read = (self.db)
                .prepare(&format!("SELECT term, doc FROM {}", tables.words))?
                .query_map([], |row| {
                    let word: String = row.get(0)?;
                    Ok((word.chars().collect(), row.get(1)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            *words = Arc::new(read);
        }
        self.words_read = Some((began, began.elapsed()));
        Ok(())
    }
}

/// Takes a page's text out, and leaves its number.
fn erase(tx: &Connection, held: &Held) -> rusqlite::Result<()> {
    let Tables {
        pages, sections, ..
    } = tables(held.is_archived);
    tx.prepare_cached(&format!("DELETE FROM {pages} WHERE rowid = ?"))?
        .execute([held.id])?;
    let first = held.id << SECTION_BITS;
    tx.prepare_cached(&format!(
        "DELETE FROM {sections} WHERE rowid BETWEEN ? AND ?"
    ))?
    .execute([first, first | ((1 << SECTION_BITS) - 1)])?;
    Ok(())
}
