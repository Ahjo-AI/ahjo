//! The words of every page and what each says of itself, in one SQLite file,
//! so a start reads only the files that changed. All of it is worked out from
//! the pages, so it is made again whenever it is missing, damaged or of
//! another format, and a page is found in it as soon as it is written.
//!
//! The archive has tables of its own: its words must not change what a word
//! counts for in the pages that hold.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::panic::resume_unwind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ahjo_core::Error;
use imbl::HashMap as Shared;
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior, ffi, params,
};

use crate::folder::{Known, Moment};
use crate::front::split;
use crate::memory::Busy;
use crate::page::Page;
use crate::pages::{self, Files, Pages, Stamp};
use crate::search::Partial;
use crate::{Places, meaning, sources, vectors};

/// How long a search waits for the words of a large brain.
const PATIENCE: Duration = Duration::from_millis(100);

const FILE: &str = "words.sqlite";
/// What `PRAGMA user_version` says of a file this code made. Raise it with
/// any change to what is in the index, [`Page`] and how one is read included:
/// the old one is then made again.
const FORMAT: i64 = 9;
/// How soon a page that did not read is tried again, and an index that failed.
const AGAIN: Duration = Duration::from_secs(1);
const AFTER_FAILURE: Duration = Duration::from_secs(10);
/// How many pages are written before searches see them.
const BATCH: usize = 500;
/// A section's row is its page's number, then its place in the page.
const SECTION_BITS: u32 = 20;
/// Up to how many words a list is read again after every write, however slow
/// the machine is at that moment.
const FEW_WORDS: usize = 20_000;
/// How old the list of words may be where reading it takes long. It serves
/// misspelt words alone.
const OLD_WORDS: Duration = Duration::from_secs(600);
/// After how many pages written they are old at once, as while a brain is
/// first indexed.
const MANY: u64 = 10_000;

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

/// The row of a page, or of one of its sections.
pub fn row_of(page: i64, section: Option<usize>) -> i64 {
    match section {
        Some(at) => (page << SECTION_BITS) | at as i64,
        None => page,
    }
}

/// The file, and connections that only read it.
pub struct Db {
    /// Names this index, however often it is opened.
    pub id: String,
    file: PathBuf,
    free: Mutex<Vec<Connection>>,
    /// Set once the file is to be made again: its pages get other numbers,
    /// so what was made of the old one must not read the new.
    is_over: RwLock<bool>,
    /// Set before that: whoever reads the words stops.
    is_ending: AtomicBool,
    /// Once they were read.
    words: Mutex<Option<Words>>,
    /// How many pages it held when it was opened.
    kept: u64,
    /// How many pages were written to the index, and at least one for each
    /// time it was written to.
    writes: AtomicU64,
    /// Why a thread could not read them, for the search that needs them.
    not_read: Mutex<Option<rusqlite::Error>>,
    /// Whether a thread of its own is reading the words.
    is_reading: AtomicBool,
}

/// Each word of some pages, and in how many it is.
#[derive(Default)]
pub struct WordList {
    /// One after the other, as a large brain has a million.
    text: String,
    /// Where each ends, and its pages.
    ends: Vec<(u32, u32)>,
}

impl WordList {
    pub fn add(&mut self, word: &str, pages: u32) {
        // Four billion letters are enough to mend a misspelt word with.
        if let Ok(end) = u32::try_from(self.text.len() + word.len()) {
            self.text.push_str(word);
            self.ends.push((end, pages));
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, u32)> {
        let mut from = 0;
        self.ends.iter().map(move |(end, pages)| {
            let word = &self.text[from..*end as usize];
            from = *end as usize;
            (word, *pages)
        })
    }
}

/// The words of the pages that hold and of the archive.
#[derive(Clone)]
struct Words {
    all: [Arc<WordList>; 2],
    /// What [`Db::writes`] was before they were read.
    writes: u64,
    /// When they were read; none for those an earlier run left.
    read: Option<Instant>,
    /// Whether that is quick enough to do whenever they are asked for.
    is_quick: bool,
    /// [`last_gone`] before they were read.
    last_gone: i64,
}

impl Words {
    fn read(db: &Connection, writes: u64, is_ending: &AtomicBool) -> rusqlite::Result<Words> {
        let read = Instant::now();
        let last_gone = last_gone(db)?;
        let of = |tables: Tables| -> rusqlite::Result<_> {
            let mut list = WordList::default();
            let mut found = db.prepare(&format!("SELECT term, doc FROM {}", tables.words))?;
            let mut rows = found.query([])?;
            while let Some(row) = rows.next()? {
                if is_ending.load(Ordering::Relaxed) {
                    return Err(made_again());
                }
                list.add(row.get_ref(0)?.as_str()?, row.get(1)?);
            }
            Ok(Arc::new(list))
        };
        let all = [of(CURRENT)?, of(ARCHIVE)?];
        let many: usize = all.iter().map(|list| list.ends.len()).sum();
        Ok(Words {
            all,
            writes,
            read: Some(read),
            is_quick: many <= FEW_WORDS || read.elapsed() <= Duration::from_millis(50),
            last_gone,
        })
    }

    /// Those an earlier run left, if reading them took it long.
    fn left(db: &Connection) -> rusqlite::Result<Option<Words>> {
        let mut all = [Arc::default(), Arc::default()];
        let mut found = db.prepare("SELECT is_archive, text, ends FROM word")?;
        let mut rows = found.query([])?;
        let mut is_there = false;
        while let Some(row) = rows.next()? {
            let mut list = WordList::default();
            let (text, ends): (&str, &[u8]) =
                (row.get_ref(1)?.as_str()?, row.get_ref(2)?.as_blob()?);
            let mut from = 0;
            for end in ends.as_chunks::<8>().0 {
                let number = |at| u32::from_le_bytes(std::array::from_fn(|byte| end[at + byte]));
                let Some(word) = text.get(from..number(0) as usize) else {
                    return Ok(None);
                };
                from = number(0) as usize;
                list.add(word, number(4));
            }
            all[usize::from(row.get::<_, bool>(0)?)] = Arc::new(list);
            is_there = true;
        }
        Ok(is_there.then_some(Words {
            all,
            writes: 0,
            read: None,
            is_quick: false,
            last_gone: 0,
        }))
    }

    /// Leaves them for the next run; not when a page went since they were
    /// read, as its words are among them. Whether it did.
    fn leave(&self, db: &mut Connection) -> rusqlite::Result<bool> {
        let tx = db.transaction()?;
        if last_gone(&tx)? != self.last_gone {
            return Ok(false);
        }
        tx.execute("DELETE FROM word", [])?;
        for (is_archive, list) in self.all.iter().enumerate() {
            let ends: Vec<u8> = (list.ends.iter())
                .flat_map(|(end, pages)| [end.to_le_bytes(), pages.to_le_bytes()])
                .flatten()
                .collect();
            tx.execute(
                "INSERT INTO word (is_archive, text, ends) VALUES (?, ?, ?)",
                params![is_archive == 1, list.text, ends],
            )?;
        }
        tx.commit().map(|()| true)
    }
}

/// What a connection that writes begins with: whatever is deleted is written
/// over, so that nothing taken out for good is left in the file.
const ERASES: &str = "PRAGMA secure_delete = ON;";

/// How long an index may take to let go of a page.
const LETTING_GO: Duration = Duration::from_secs(60);

/// The index of the server that runs. There always is one, so one that is not
/// where it should be was moved, and holds what it held.
fn beside_the_server(folder: &Path) -> Result<Connection, Error> {
    let file = folder.join(FILE);
    let is_there = file.try_exists().map_err(|why| not_emptied(folder, why))?;
    if !is_there {
        return Err(not_emptied(folder, NOT_THERE));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let open = || {
        let db = Connection::open_with_flags(&file, flags)?;
        db.busy_timeout(Duration::from_secs(5))?;
        Ok(db)
    };
    open().map_err(|why: rusqlite::Error| not_emptied(folder, why))
}

fn not_emptied(folder: &Path, why: impl std::fmt::Display) -> Error {
    let file = folder.join(FILE);
    let message = format!(
        "the search index, which was looked for at {}, may still hold what was deleted: {why}",
        file.display()
    );
    Error::new("index_failed", message)
}

/// Which file the index in `folder` is, to tell it from one that comes in its
/// place: a server makes another as soon as its own is gone, and the first may
/// only have been moved.
pub fn which(folder: &Path) -> Result<String, Error> {
    let found = std::fs::metadata(folder.join(FILE)).map_err(|why| {
        match why.kind() == std::io::ErrorKind::NotFound {
            true => not_emptied(folder, NOT_THERE),
            false => not_emptied(folder, why),
        }
    })?;
    #[cfg(unix)]
    let which = {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", found.dev(), found.ino())
    };
    #[cfg(not(unix))]
    let which = format!("{:?}", found.created().ok());
    Ok(which)
}

const NOT_THERE: &str = "it is not there. Start Ahjo Brain again, which \
     makes a new one";

/// Refuses while the index in `folder` is of a server that leaves remains of
/// what it deletes, or that keeps it otherwise than this build.
pub fn is_letting_go(folder: &Path) -> Result<(), Error> {
    let db = beside_the_server(folder)?;
    let format: i64 = (db.query_row("PRAGMA user_version", [], |row| row.get(0)))
        .map_err(|why| not_emptied(folder, why))?;
    match format == FORMAT {
        true => Ok(()),
        false => Err(Error::new(
            "index_failed",
            "the brain's server is of another version than this command, or is still making its \
             search index; restart it with this version and try again",
        )),
    }
}

/// What the index may hold no more.
pub struct Gone<'a> {
    /// The page's path, unless another page is there now.
    pub place: Option<&'a str>,
    pub hashes: &'a [String],
    /// The pages that may name them.
    pub stay: &'a BTreeSet<String>,
}

impl Gone<'_> {
    fn is_held(&self, folder: &Path, db: &Connection) -> Result<bool, Error> {
        let at_place = |place| {
            let held = db.query_row("SELECT 1 FROM item WHERE place = ?", [place], |_| Ok(()));
            held.optional().map(|held| held.is_some())
        };
        if let Some(place) = self.place {
            if at_place(place).map_err(|why| not_emptied(folder, why))? {
                return Ok(true);
            }
            let vectors = folder.join(meaning::FILE);
            if vectors::holds(&vectors, vectors::key(place))
                .map_err(|why| not_emptied(folder, why))?
            {
                return Ok(true);
            }
        }
        let mut naming = (db.prepare_cached("SELECT place FROM item WHERE instr(front, ?) > 0"))
            .map_err(|why| not_emptied(folder, why))?;
        for hash in self.hashes {
            let mut places = naming
                .query([hash])
                .map_err(|why| not_emptied(folder, why))?;
            while let Some(row) = places.next().map_err(|why| not_emptied(folder, why))? {
                if !self.stay.contains(
                    &row.get::<_, String>(0)
                        .map_err(|why| not_emptied(folder, why))?,
                ) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

/// Whether the index in `folder` holds what is gone.
pub fn holds(folder: &Path, gone: &Gone) -> Result<bool, Error> {
    gone.is_held(folder, &beside_the_server(folder)?)
}

/// Returns once the index in `folder` holds nothing of what is gone, and its
/// log, where what it deleted may still stand, is empty.
pub fn let_go(folder: &Path, gone: &Gone) -> Result<(), Error> {
    is_letting_go(folder)?;
    let mut db = beside_the_server(folder)?;
    let began = Instant::now();
    let mut are_words_new = false;
    loop {
        let why = match gone.is_held(folder, &db)? {
            true => "the server has not followed the pages yet",
            false => {
                if !are_words_new {
                    leave_anew(&mut db).map_err(|why| not_emptied(folder, why))?;
                    are_words_new = true;
                }
                let is_busy: rusqlite::Result<bool> =
                    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0));
                match is_busy {
                    Ok(false) => return Ok(()),
                    Ok(true) => "others keep reading it",
                    Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
                        "others keep writing it"
                    }
                    Err(error) => return Err(not_emptied(folder, error)),
                }
            }
        };
        if began.elapsed() >= LETTING_GO {
            return Err(not_emptied(folder, why));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Reads the words again that were left for the next start, if any were: a
/// server does so only now and then, and they are of the pages as they were.
fn leave_anew(db: &mut Connection) -> rusqlite::Result<()> {
    if !db.query_row("SELECT EXISTS (SELECT 1 FROM word)", [], |row| row.get(0))? {
        return Ok(());
    }
    db.execute_batch(ERASES)?;
    waits(db);
    loop {
        let words = Words::read(db, 0, &AtomicBool::new(false))?;
        if words.leave(db)? {
            return Ok(());
        }
    }
}

/// The number of the last page that went.
fn last_gone(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row(
        "SELECT coalesce(max(change), 0) FROM absent WHERE NOT is_there",
        [],
        |row| row.get(0),
    )
}

/// Has the transactions of `db` wait for another writer. One that reads
/// before it writes would fail at once when the other has written since.
fn waits(db: &mut Connection) {
    db.set_transaction_behavior(TransactionBehavior::Immediate);
}

fn made_again() -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        ffi::Error::new(ffi::SQLITE_BUSY),
        Some("the index is being made again; search again".into()),
    )
}

impl Db {
    pub fn read<T>(
        &self,
        run: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        let is_over = self.is_over.read().unwrap_or_else(PoisonError::into_inner);
        if *is_over {
            return Err(made_again());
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

    /// The words of a table, for what is misspelt. Read again by `db` after
    /// each write; in a large brain by a thread, now and then. None when that
    /// one has none yet that will do: a search does not wait for it.
    pub fn words(
        self: &Arc<Db>,
        db: &Connection,
        is_archive: bool,
    ) -> rusqlite::Result<Option<Arc<WordList>>> {
        let asked = Instant::now();
        let mut has_waited = false;
        loop {
            // The thread cannot begin once this is to end, which waits for
            // the search.
            if self.is_ending.load(Ordering::Relaxed) {
                return Err(made_again());
            }
            let is_reading = self.is_reading.load(Ordering::SeqCst);
            let writes = self.writes.load(Ordering::SeqCst);
            let is_large = self.kept + writes >= MANY;
            {
                let mut words = self.words.lock().unwrap_or_else(PoisonError::into_inner);
                let of = |words: &Words| Ok(Some(words.all[usize::from(is_archive)].clone()));
                match &mut *words {
                    Some(words) if !words.is_quick || words.writes == writes => return of(words),
                    old if !is_large && !is_reading => {
                        return of(old.insert(Words::read(db, writes, &self.is_ending)?));
                    }
                    _ => {}
                }
            }
            if is_large {
                let is_over = asked.elapsed() >= PATIENCE;
                if !is_reading {
                    // One from before says nothing of now.
                    if has_waited && let Some(error) = lock(&self.not_read).take() {
                        return Err(error);
                    }
                    if !is_over {
                        self.read_words(writes);
                    }
                }
                has_waited = true;
                if is_over {
                    let held = lock(&self.words);
                    let held = held
                        .as_ref()
                        .filter(|held| writes.saturating_sub(held.writes) < MANY);
                    return Ok(held.map(|held| held.all[usize::from(is_archive)].clone()));
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Reads the words again where that takes long and they are old, as
    /// nobody should wait for it.
    fn refresh_words(self: &Arc<Db>) {
        let writes = self.writes.load(Ordering::SeqCst);
        let is_due = match self.words.try_lock() {
            Ok(words) => words.as_ref().is_none_or(|words| {
                let is_old = words.read.is_none_or(|read| read.elapsed() >= OLD_WORDS);
                let since = writes - words.writes;
                since >= MANY || (!words.is_quick && since > 0 && is_old)
            }),
            // Somebody is reading them.
            Err(_) => false,
        };
        if is_due {
            self.read_words(writes);
        }
    }

    /// Reads the words in a thread of its own, unless one does, and leaves
    /// them for the next start.
    fn read_words(self: &Arc<Db>, writes: u64) {
        if self.is_reading.swap(true, Ordering::SeqCst) {
            return;
        }
        *lock(&self.not_read) = None;
        let reading = Reading(self.clone());
        thread::spawn(move || {
            let _busy = Busy;
            let all = &reading.0;
            let read = all.read(|db| {
                let words = Words::read(db, writes, &all.is_ending)?;
                {
                    let mut held = all.words.lock().unwrap_or_else(PoisonError::into_inner);
                    // A search may have read newer ones meanwhile.
                    if (held.as_ref()).is_none_or(|held| held.writes <= words.writes) {
                        *held = Some(words.clone());
                    }
                }
                // What is wrong with writing, the next write tells.
                let _ = all.leave(&words);
                Ok(())
            });
            *lock(&all.not_read) = read.err();
        });
    }

    /// Keeps `words` for the next start, if that saves it time.
    fn leave(&self, words: &Words) -> rusqlite::Result<()> {
        if words.is_quick {
            return Ok(());
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut db = Connection::open_with_flags(&self.file, flags)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(ERASES)?;
        waits(&mut db);
        words.leave(&mut db).map(|_| ())
    }

    /// Whether `error` says that the index must be made again.
    pub fn is_lost(&self, error: &rusqlite::Error) -> bool {
        is_damage(error) || !self.file.exists()
    }

    /// Waits for the searches that are reading, and lets no other begin.
    /// A thread that went on with its connection after the brain was closed
    /// would meet the files of the index made next.
    fn end(&self) {
        self.is_ending.store(true, Ordering::Relaxed);
        *self.is_over.write().unwrap_or_else(PoisonError::into_inner) = true;
        (self.free.lock().unwrap_or_else(PoisonError::into_inner)).clear();
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// While it is there, a thread reads the words.
struct Reading(Arc<Db>);

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.is_reading.store(false, Ordering::SeqCst);
    }
}

/// What a search answers from: the index, and the pages it was made of.
pub struct View {
    pub db: Arc<Db>,
    pub moment: Arc<Moment>,
    /// By its number in the index.
    pub pages: Shared<i64, Arc<Page>>,
    /// The number of the last change that this holds.
    pub change: i64,
    /// Whether all that `moment` changed is in it, removed pages too. A start
    /// shows what the index held before it looks.
    pub is_followed: bool,
    pub partial: Option<Partial>,
}

/// What searches see of the index.
pub struct Index {
    view: RwLock<Result<Arc<View>, String>>,
}

impl Index {
    /// Opens the index of `places`, and gives what it knows of the pages. One
    /// that cannot be opened fails the searches.
    pub fn open(places: &Places) -> (Arc<Index>, Writer, Known) {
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
            told: None,
            #[cfg(test)]
            said: Vec::new(),
        };
        let known = writer.reopen().unwrap_or_else(|error| {
            writer.failed(&error);
            Known::default()
        });
        (index, writer, known)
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
    stamp: Option<Stamp>,
    is_archived: bool,
}

struct Open {
    db: Connection,
    readers: Arc<Db>,
    /// By path.
    held: HashMap<String, Held>,
    /// The files that `held` is of, but for `unread`.
    followed: Files,
    /// Pages whose text is still to be written, or looked at.
    unread: HashSet<String>,
    /// The pages that are there and do not read.
    faulty: HashSet<String>,
    /// What links called the pages that a start found kept without a stamp.
    /// `followed` lacks those, so nothing else tells that a name was left.
    old_names: Vec<String>,
    /// The policy that what is kept of the pages was read with, when all of
    /// it was.
    policy_text: Option<String>,
    /// The pages whose text is written, by their numbers.
    shown: Shared<i64, Arc<Page>>,
    /// The number of the last change.
    change: i64,
}

/// The one writer of the index.
pub struct Writer {
    folder: PathBuf,
    sources: PathBuf,
    index: Arc<Index>,
    open: Option<Open>,
    /// The index is being made again because it was damaged.
    was_damaged: bool,
    /// The failure that was told last, until the index holds the pages again.
    told: Option<String>,
    /// What went to the log.
    #[cfg(test)]
    said: Vec<String>,
    /// Set to leave the rest for the next start.
    pub is_stopped: Arc<AtomicBool>,
}

/// What the index must do to hold the pages of a moment.
#[derive(Default)]
struct Work {
    /// The pages whose text it lacks, with their stamps.
    write: Vec<(Arc<Page>, Option<Stamp>)>,
    /// The pages that say something else though their files are the same.
    front: Vec<Arc<Page>>,
    forget: Vec<String>,
    /// The pages that do not read.
    faulty: Vec<String>,
    /// The pages with a link that may mean another page than it did.
    relinked: HashSet<String>,
}

impl Writer {
    /// Opens the file, and gives what it knows of the pages.
    fn reopen(&mut self) -> rusqlite::Result<Known> {
        let (open, known) = match Open::at(&self.folder) {
            Err(error) if is_damage(&error) => {
                self.damaged();
                Open::at(&self.folder)?
            }
            open => open?,
        };
        self.open = Some(open);
        Ok(known)
    }

    /// Shows what the index holds of `now`, before anything is written.
    pub fn begin(&mut self, now: &Arc<Moment>) {
        if let Some(open) = &mut self.open {
            let work = open.work(now);
            open.show(&work, now);
            self.show(now, work.write.len(), false);
        }
    }

    /// Makes the index hold the pages of `now`. A file of the index that
    /// turns out to be damaged or gone is made again. Says how soon it has to be
    /// tried again, if some of it has.
    pub fn follow(&mut self, root: &Path, now: &Arc<Moment>) -> Option<Duration> {
        let mut done = self.write(root, now);
        // Writing to a deleted file does not fail while it is open.
        let is_gone = self.open.is_some() && !self.folder.join(FILE).exists();
        if is_gone || done.as_ref().is_err_and(is_damage) {
            self.damaged();
            done = self.write(root, now);
        }
        match done {
            Ok(is_all) => {
                self.was_damaged = false;
                self.told = None;
                (!is_all).then_some(AGAIN)
            }
            Err(error) => {
                self.failed(&error);
                Some(AFTER_FAILURE)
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
        // One that fails is damaged at each try, and has been told of.
        if self.told.is_none() {
            self.say(format!(
                "ahjo: the brain's search index {} was damaged or deleted; it is being made again",
                self.folder.join(FILE).display()
            ));
        }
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
        // Told once, however often it is tried.
        if self.told.as_ref() != Some(&why) {
            self.say(format!("ahjo: the brain's search index failed: {why}"));
            self.told = Some(why.clone());
        }
        self.index.set(Err(why));
        self.close();
    }

    fn say(&mut self, line: String) {
        eprintln!("{line}");
        #[cfg(test)]
        self.said.push(line);
    }

    /// False when a page could not be read.
    fn write(&mut self, root: &Path, now: &Arc<Moment>) -> rusqlite::Result<bool> {
        if self.open.is_none() {
            self.reopen()?;
            self.begin(now);
        }
        let Some(open) = &mut self.open else {
            return Ok(true);
        };
        let work = open.work(now);
        open.forget(&work, now)?;
        open.show(&work, now);
        let mut waiting = work.write;
        let mut unread = HashSet::new();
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
                self.show(now, unread.len() + waiting.len(), false);
            }
        }
        self.show(now, unread.len(), true);
        let is_all = unread.is_empty();
        if let Some(open) = &mut self.open {
            open.unread = unread;
            open.old_names = Vec::new();
            open.followed = now.files.clone();
            open.keep_policy(now)?;
        }
        Ok(is_all)
    }

    /// Lets searches see what is written: all but `left` pages of `now`.
    fn show(&self, now: &Arc<Moment>, left: usize, is_followed: bool) {
        let Some(open) = &self.open else {
            return;
        };
        let of = now.pages.count();
        self.index.set(Ok(Arc::new(View {
            db: open.readers.clone(),
            moment: now.clone(),
            pages: open.shown.clone(),
            change: open.change,
            is_followed,
            partial: (left > 0).then_some(Partial {
                done: of - left,
                of,
                was_damaged: self.was_damaged,
            }),
        })));
    }

    /// Has the list of words read again, if it is due.
    pub fn refresh_words(&self) {
        if let Some(open) = &self.open {
            open.readers.refresh_words();
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.close();
    }
}

impl Open {
    fn at(folder: &Path) -> rusqlite::Result<(Open, Known)> {
        std::fs::create_dir_all(folder)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        let file = folder.join(FILE);
        let mut db = Connection::open(&file)?;
        // FULL: a reader is told only of changes that a crash does not lose.
        // Whoever leaves the words may hold the file for long on a slow disk.
        db.execute_batch(
            "PRAGMA busy_timeout = 60000; PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;",
        )?;
        db.execute_batch(ERASES)?;
        waits(&mut db);
        let format: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if format != FORMAT {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("index.sql"))?;
            tx.commit()?;
            // One made before may hold remains of pages that are gone. Only
            // then is it of this format: cut off here, it is made again.
            db.execute_batch("VACUUM")?;
            db.pragma_update(None, "user_version", FORMAT)?;
        }
        let policy_text: Option<String> =
            (db.query_row("SELECT policy FROM made", [], |row| row.get(0))).optional()?;
        let Kept {
            held,
            pages,
            mut unread,
            old_names,
        } = kept(&db)?;
        let known = match &policy_text {
            Some(policy_text) => Known {
                policy_text: policy_text.clone(),
                files: Files::kept(pages),
            },
            None => {
                unread = held.keys().cloned().collect();
                Known::default()
            }
        };
        let words = Words::left(&db)?;
        let is_waited_for = words.is_none() && !held.is_empty();
        let change = db.query_row(
            "SELECT max(coalesce((SELECT max(change) FROM item), 0), \
             coalesce((SELECT max(change) FROM absent), 0))",
            [],
            |row| row.get(0),
        )?;
        let faulty = (db.prepare("SELECT place FROM absent WHERE is_there")?)
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let readers = Arc::new(Db {
            id: db.query_row("SELECT id FROM identity", [], |row| row.get(0))?,
            file,
            free: Mutex::default(),
            is_over: RwLock::default(),
            is_ending: AtomicBool::new(false),
            words: Mutex::new(words),
            kept: held.len() as u64,
            // Others may have come since those that were left.
            writes: AtomicU64::new(1),
            not_read: Mutex::default(),
            is_reading: AtomicBool::new(false),
        });
        if is_waited_for {
            // Long in a large brain, and only a misspelt word waits for it.
            readers.read_words(1);
        }
        let open = Open {
            db,
            readers,
            unread,
            old_names,
            faulty,
            followed: known.files.clone(),
            held,
            policy_text,
            shown: Shared::new(),
            change,
        };
        Ok((open, known))
    }

    /// What is to be done for `now`, going by what changed since the last
    /// moment that was followed to its end.
    fn work(&self, now: &Moment) -> Work {
        let mut work = Work::default();
        let mut look = |read: &pages::Read| {
            let (page, stamp) = (&read.page, read.stamp());
            if page.fault.is_some() {
                work.faulty.push(page.path.clone());
                if self.held.contains_key(&page.path) {
                    work.forget.push(page.path.clone());
                }
                return;
            }
            let is_held = (self.held.get(&page.path)).is_some_and(|held| {
                stamp.is_some() && held.stamp == stamp && held.is_archived == page.is_archived
            });
            match is_held {
                true => work.front.push(page.clone()),
                false => work.write.push((page.clone(), stamp)),
            }
        };
        let mut gone = HashSet::new();
        // A name that a page takes or leaves is one that links may mean.
        let mut names: HashSet<String> = self.old_names.iter().cloned().collect();
        for change in self.followed.changes(&now.files) {
            let [old, new] = [change.old, change.new]
                .map(|read| read.map(|read| (&read.page.path, Pages::link_names(&read.page))));
            if old != new {
                names.extend(
                    [old, new]
                        .into_iter()
                        .flatten()
                        .flat_map(|(_, names)| names),
                );
            }
            match change.new {
                Some(new) => look(new),
                None => drop(gone.insert(change.path().to_owned())),
            }
        }
        for path in &self.unread {
            match now.files.read(path) {
                // Else it was among the changes.
                Some(read) if self.followed.read(path) == Some(read) => look(read),
                Some(_) => {}
                None => drop(gone.insert(path.clone())),
            }
        }
        gone.extend(
            (self.faulty.iter())
                .filter(|path| now.files.read(path).is_none())
                .cloned(),
        );
        (work.forget).extend(
            (gone.into_iter())
                .filter(|path| self.held.contains_key(path) || self.faulty.contains(path)),
        );
        // A policy read anew numbers every page, as does an index not yet
        // written.
        if self.policy_text.as_ref() == Some(&now.policy_text) {
            work.relinked = (names.iter())
                .flat_map(|name| now.pages.naming(name))
                .map(|page| page.path.clone())
                .collect();
        }
        work
    }

    /// Takes out what is gone, and keeps what pages say now under another
    /// policy.
    fn forget(&mut self, work: &Work, now: &Moment) -> rusqlite::Result<()> {
        let is_other = self.policy_text.as_ref() != Some(&now.policy_text);
        let is_idle = work.forget.is_empty() && work.faulty.is_empty() && work.relinked.is_empty();
        if is_idle && !is_other {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        let change = &mut self.change;
        for path in &work.forget {
            if let Some(held) = self.held.remove(path) {
                erase(&tx, &held)?;
                tx.execute("DELETE FROM item WHERE id = ?", [held.id])?;
                self.shown.remove(&held.id);
            }
            self.faulty.remove(path);
        }
        self.faulty.extend(work.faulty.iter().cloned());
        let faulty: HashSet<&String> = work.faulty.iter().collect();
        let gone = (work.forget.iter()).filter(|path| !faulty.contains(path));
        for (path, is_there) in
            (gone.map(|path| (path, false))).chain(work.faulty.iter().map(|path| (path, true)))
        {
            tx.prepare_cached(
                "INSERT OR REPLACE INTO absent (place, is_there, change) VALUES (?, ?, ?)",
            )?
            .execute(params![path, is_there, next(change)])?;
        }
        if is_other {
            // Kept again when all the pages are of one policy.
            tx.execute("DELETE FROM made", [])?;
            let mut keep =
                tx.prepare_cached("UPDATE item SET front = ?, change = ? WHERE id = ?")?;
            for page in &work.front {
                if let Some(held) = self.held.get(&page.path) {
                    keep.execute(params![front(page), next(change), held.id])?;
                }
            }
        }
        for path in &work.relinked {
            if let Some(held) = self.held.get(path) {
                tx.prepare_cached("UPDATE item SET change = ? WHERE id = ?")?
                    .execute([next(change), held.id])?;
            }
        }
        tx.commit()?;
        self.readers.writes.fetch_add(1, Ordering::SeqCst);
        if is_other {
            self.policy_text = None;
        }
        Ok(())
    }

    /// Says that all that is kept of the pages was read with one policy.
    fn keep_policy(&mut self, now: &Moment) -> rusqlite::Result<()> {
        // With a fault, the pages are read by the policy before it.
        if self.policy_text.is_some() || now.policy_fault.is_some() || !self.unread.is_empty() {
            return Ok(());
        }
        (self.db).execute("INSERT INTO made (policy) VALUES (?)", [&now.policy_text])?;
        self.policy_text = Some(now.policy_text.clone());
        Ok(())
    }

    /// Makes `shown` the pages of `now` whose text is written.
    fn show(&mut self, work: &Work, now: &Moment) {
        for (page, _) in &work.write {
            if let Some(held) = self.held.get(&page.path) {
                self.shown.remove(&held.id);
            }
        }
        let all: Vec<&Arc<Page>> = match self.shown.is_empty() {
            true => {
                let waiting: HashSet<&str> =
                    (work.write.iter().map(|(page, _)| page.path.as_str())).collect();
                (now.pages.iter())
                    .filter(|page| !waiting.contains(page.path.as_str()))
                    .collect()
            }
            false => work.front.iter().collect(),
        };
        for page in all {
            if let Some(held) = self.held.get(&page.path) {
                self.shown.insert(held.id, page.clone());
            }
        }
    }

    /// Writes the pages of `batch`, and gives back those that did not read.
    fn put(
        &mut self,
        root: &Path,
        store: &Path,
        batch: Vec<(Arc<Page>, Option<Stamp>)>,
    ) -> rusqlite::Result<Vec<String>> {
        let tx = self.db.transaction()?;
        let (mut written, mut unread) = (Vec::new(), Vec::new());
        for (page, stamp) in batch {
            let Ok((_, bytes)) = pages::read(&root.join(&page.path)) else {
                unread.push(page.path.clone());
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let body = split(&text).body;
            // What is only in the file a source was made from is found too.
            let stored = (page.stored.as_ref()).and_then(|name| sources::text(store, name));
            let whole = match &stored {
                Some(stored) => format!("{body}\n\n{stored}"),
                None => body.to_owned(),
            };
            let shown = stamp.map_or_else(String::new, Stamp::to_text);
            let front = front(&page);
            let before = self.held.get(&page.path);
            let is_same = match before {
                Some(before) => is_written(&tx, before, &front, &whole)?,
                None => false,
            };
            if let Some(before) = before
                && !is_same
            {
                erase(&tx, before)?;
            }
            let id = match before {
                Some(before) => {
                    tx.prepare_cached(
                        "UPDATE item SET stamp = ?, is_archived = ?, front = ?, change = ? \
                         WHERE id = ?",
                    )?
                    .execute(params![
                        shown,
                        page.is_archived,
                        front,
                        next(&mut self.change),
                        before.id
                    ])?;
                    before.id
                }
                None => {
                    tx.prepare_cached(
                        "INSERT INTO item (kind, place, stamp, is_archived, front, change) \
                         VALUES ('page', ?, ?, ?, ?, ?)",
                    )?
                    .execute(params![
                        page.path,
                        shown,
                        page.is_archived,
                        front,
                        next(&mut self.change)
                    ])?;
                    let id = tx.last_insert_rowid();
                    tx.prepare_cached("DELETE FROM absent WHERE place = ?")?
                        .execute([&page.path])?;
                    self.faulty.remove(&page.path);
                    id
                }
            };
            let held = Held {
                id,
                stamp,
                is_archived: page.is_archived,
            };
            if is_same {
                written.push((page, held));
                continue;
            }
            let Tables {
                pages, sections, ..
            } = tables(page.is_archived);
            let aliases = page.aliases.join(" ");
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
            written.push((page, held));
        }
        tx.commit()?;
        let many = written.len().max(1) as u64;
        self.readers.writes.fetch_add(many, Ordering::SeqCst);
        for (page, held) in written {
            self.shown.insert(held.id, page.clone());
            self.held.insert(page.path.clone(), held);
        }
        Ok(unread)
    }
}

/// The number of a change after `last`, which it then is: the time, unless
/// that has gone back. So an index put back from a copy does not give a number
/// again that somebody has read.
fn next(last: &mut i64) -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| i64::try_from(now.as_micros()).unwrap_or(0));
    *last = now.max(*last + 1);
    *last
}

/// What a page says of itself, as the index keeps it.
fn front(page: &Page) -> String {
    serde_json::to_string(page).unwrap_or_default()
}

/// What the index holds.
#[derive(Default)]
struct Kept {
    /// By path.
    held: HashMap<String, Held>,
    pages: Vec<(Stamp, Arc<Page>)>,
    /// Those of `held` that are not in `pages`: the front does not read, or
    /// the file may have changed unseen. They are read from their files.
    unread: HashSet<String>,
    /// The names that links had for those.
    old_names: Vec<String>,
}

fn kept(db: &Connection) -> rusqlite::Result<Kept> {
    /// How many rows are read at once by several threads: all of a large
    /// brain's would fill the memory.
    const ROWS: usize = 2000;
    let threads = thread::available_parallelism().map_or(1, |many| many.get().min(8));
    let (send, receive) = mpsc::sync_channel::<Vec<(String, Held, String)>>(threads);
    let receive = Mutex::new(receive);
    let parse = || {
        let mut held = Vec::new();
        let mut kept = Kept::default();
        loop {
            let next = (receive.lock().unwrap_or_else(PoisonError::into_inner)).recv();
            let Ok(rows) = next else {
                return (held, kept);
            };
            for (path, row, front) in rows {
                let page = serde_json::from_str::<Page>(&front).ok();
                match (row.stamp, page) {
                    (Some(stamp), Some(page)) if page.path == path => {
                        kept.pages.push((stamp, Arc::new(page)));
                    }
                    (_, page) => {
                        kept.unread.insert(path.clone());
                        let names = page.iter().flat_map(Pages::link_names);
                        kept.old_names.extend(names);
                    }
                }
                held.push((path, row));
            }
        }
    };
    thread::scope(|scope| {
        let running: Vec<_> = (0..threads).map(|_| scope.spawn(parse)).collect();
        let sent = (|| {
            let mut found = db.prepare("SELECT place, id, stamp, is_archived, front FROM item")?;
            let mut rows = found.query([])?;
            let mut part = Vec::with_capacity(ROWS);
            while let Some(row) = rows.next()? {
                let held = Held {
                    id: row.get(1)?,
                    stamp: Stamp::of_text(row.get_ref(2)?.as_str()?),
                    is_archived: row.get(3)?,
                };
                part.push((row.get(0)?, held, row.get(4)?));
                if part.len() == ROWS {
                    let _ = send.send(std::mem::replace(&mut part, Vec::with_capacity(ROWS)));
                }
            }
            let _ = send.send(part);
            rusqlite::Result::Ok(())
        })();
        drop(send);
        let mut all = Kept::default();
        for one in running {
            let (held, kept) = one.join().unwrap_or_else(|panic| resume_unwind(panic));
            all.held.extend(held);
            all.pages.extend(kept.pages);
            all.unread.extend(kept.unread);
            all.old_names.extend(kept.old_names);
        }
        sent.map(|()| all)
    })
}

/// Whether what is written of the page `held` is what it says now, `front`,
/// and its text `whole`. A page read again is most often the same: each one
/// written shortly before it was read has no stamp, and a start reads it
/// again. To erase and write a text takes many times as long as to compare
/// it, and whoever commits waits until all are followed (ahjo-avt4).
fn is_written(tx: &Connection, held: &Held, front: &str, whole: &str) -> rusqlite::Result<bool> {
    let pages = tables(held.is_archived).pages;
    tx.prepare_cached(&format!(
        "SELECT EXISTS (SELECT 1 FROM item WHERE id = ?1 AND front = ?2) \
         AND EXISTS (SELECT 1 FROM {pages} WHERE rowid = ?1 AND body = ?3)"
    ))?
    .query_row(params![held.id, front, whole], |row| row.get(0))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Policy;

    /// What an index of `FORMAT` keeps of this page. A build that reads it
    /// otherwise would go on from what the one before it kept.
    const KEPT: &str = r#"{"slug":"keel","path":"notes/keel.md","collection":"notes","is_archived":false,"kind":"note","title":"Keel","summary":"A keel","facets":[],"aliases":["Backbone"],"origin":"","entity":"part","relations":[["SameAs","spine"]],"links":["mast"],"stored":null,"updated":null,"words":7,"expires":"2031-02-03","expired_on":null,"expired_from":null,"parts":[],"front_lines":8,"errors":[],"expiry_errors":[],"fault":null}"#;

    #[test]
    fn a_page_kept_otherwise_has_the_index_made_again() {
        let policy = Policy::read("[collections.notes]\n").unwrap();
        let text = "---\nkind: note\nsummary: A keel\naliases: [Backbone]\nentity: part\n\
                    expires: 2031-02-03\nsame_as: [\"[[spine]]\"]\n---\n# Keel\n\nSee [[ and [[mast\\|the mast]].\n";
        let page = Page::read("notes/keel.md", text, &policy);
        assert_eq!(
            (FORMAT, front(&page).as_str()),
            (9, KEPT),
            "raise FORMAT, then set both here"
        );
    }

    /// A folder with one page, and where its index goes.
    fn made() -> (tempfile::TempDir, Places) {
        let dir = tempfile::tempdir().unwrap();
        let places = Places {
            pages: dir.path().join("pages"),
            index: dir.path().join("index"),
            sources: dir.path().join("sources"),
            model: None,
            policy: String::new(),
        };
        std::fs::create_dir_all(&places.pages).unwrap();
        (dir, places)
    }

    /// Format 5 read a `[[` left open as a link: a page that has not changed
    /// since would keep it.
    #[test]
    fn an_index_of_an_older_format_is_made_again() {
        let (_dir, places) = made();
        std::fs::write(places.pages.join("keel.md"), "# Keel\n\nA [[ left open.\n").unwrap();
        for (format, kept) in [(FORMAT, 1), (5, 0)] {
            let (_index, mut writer, known) = Index::open(&places);
            let folder = crate::folder::Folder::new(&places.pages, "", known);
            assert_eq!(writer.follow(&places.pages, &folder.now().unwrap()), None);
            drop(writer);
            let db = Connection::open(places.index.join(FILE)).unwrap();
            db.pragma_update(None, "user_version", format).unwrap();
            drop(db);
            let (_index, writer, _) = Index::open(&places);
            let db = &writer.open.as_ref().unwrap().db;
            let count = db.query_row("SELECT count(*) FROM item", [], |row| row.get::<_, i64>(0));
            assert_eq!(count.unwrap(), kept, "{format}");
        }
    }

    /// Erasing and writing every text again kept whoever committed after a
    /// crash waiting, on a slow machine for a minute (ahjo-avt4).
    #[test]
    fn a_start_writes_no_text_again_that_is_the_same() {
        let (_dir, places) = made();
        let put = |name: &str, text: &str| {
            std::fs::write(places.pages.join(format!("{name}.md")), text).unwrap();
        };
        let names = ["keel", "mast", "oar"];
        for name in names {
            put(name, &format!("# The {name}\n\nOf oak.\n"));
        }
        let follow = || {
            let (index, mut writer, known) = Index::open(&places);
            let folder = crate::folder::Folder::new(&places.pages, "", known);
            let unread = writer.open.as_ref().unwrap().unread.len();
            assert_eq!(writer.follow(&places.pages, &folder.now().unwrap()), None);
            let of = |word: &str| {
                let asked = crate::Search {
                    words: word.into(),
                    ..Default::default()
                };
                let view = index.view().unwrap();
                view.search(&places.pages, &asked, None)
                    .unwrap()
                    .found
                    .len()
            };
            let found = (of("oak"), of("elm"));
            // Everything the words are kept in.
            let db = &writer.open.as_ref().unwrap().db;
            let kept = |table: &str| -> Vec<(i64, Vec<u8>)> {
                let rows = format!("SELECT id, block FROM {table}_data ORDER BY id");
                (db.prepare(&rows).unwrap())
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap()
            };
            let kept = [kept("page"), kept("section")];
            // As of pages that were read just after they were written, however
            // long this test takes: the next start reads each again.
            db.execute("UPDATE item SET stamp = ''", []).unwrap();
            (unread, found, kept)
        };
        let (_, found, first) = follow();
        assert_eq!(found, (3, 0));
        let (unread, found, again) = follow();
        assert_eq!((unread, found), (3, (3, 0)));
        assert!(first == again, "the same texts were written again");

        // One that is another now is written, alone.
        put("mast", "# The mast\n\nOf elm.\n");
        let (unread, found, changed) = follow();
        assert_eq!((unread, found), (3, (2, 1)));
        assert!(again != changed);
    }

    /// Else another's commit between what it reads and what it writes would
    /// fail it, however long it is ready to wait.
    #[test]
    fn nobody_else_writes_between_what_the_writer_reads_and_writes() {
        let (_dir, places) = made();
        let (_index, mut writer, _) = Index::open(&places);
        // Such as the thread that leaves the words for the next start.
        let other = Connection::open(places.index.join(FILE)).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        let leaves = || other.execute("DELETE FROM word", []);

        let tx = writer.open.as_mut().unwrap().db.transaction().unwrap();
        let count = |tx: &Connection| {
            tx.query_row("SELECT count(*) FROM item", [], |row| row.get::<_, i64>(0))
        };
        assert_eq!(count(&tx).unwrap(), 0);
        assert!(leaves().is_err());
        tx.execute("DELETE FROM item", []).unwrap();
        tx.commit().unwrap();
        leaves().unwrap();
    }

    /// Such as on a full disk: the index opens each time, and takes nothing.
    #[test]
    fn words_read_before_a_page_went_are_not_left() {
        let (_dir, places) = made();
        let keel = places.pages.join("keel.md");
        std::fs::write(&keel, "---\nkind: note\n---\n# Keel\n").unwrap();
        let (_index, mut writer, known) = Index::open(&places);
        let folder = crate::folder::Folder::new(&places.pages, "", known);
        writer.follow(&places.pages, &folder.now().unwrap());
        let file = places.index.join(FILE);
        let mut db = Connection::open(file).unwrap();
        waits(&mut db);
        let read = || {
            Words::read(
                &Connection::open(places.index.join(FILE)).unwrap(),
                0,
                &AtomicBool::new(false),
            )
        };
        let before = read().unwrap();
        assert!(before.leave(&mut db).unwrap());
        std::fs::remove_file(&keel).unwrap();
        folder.look().unwrap();
        writer.follow(&places.pages, &folder.now().unwrap());
        assert!(!before.leave(&mut db).unwrap());
        assert!(read().unwrap().leave(&mut db).unwrap());
    }

    #[test]
    fn a_failure_that_lasts_is_told_once() {
        let (_dir, places) = made();
        std::fs::write(places.pages.join("keel.md"), "# Keel\n").unwrap();
        let (index, mut writer, known) = Index::open(&places);
        let folder = crate::folder::Folder::new(&places.pages, "", known);
        let now = folder.now().unwrap();
        let does = |what: &str| {
            let db = Connection::open(places.index.join(FILE)).unwrap();
            db.execute_batch(what).unwrap();
        };
        does("CREATE TRIGGER full BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT, 'full'); END");
        for _ in 0..3 {
            assert_eq!(writer.follow(&places.pages, &now), Some(AFTER_FAILURE));
        }
        assert_eq!(writer.said.len(), 1, "{:?}", writer.said);
        assert!(writer.said[0].ends_with("full"), "{:?}", writer.said);
        does("DROP TRIGGER full");
        assert_eq!(writer.follow(&places.pages, &now), None);
        assert!(index.view().is_ok());

        // Once it has worked, the same failure is news.
        does("CREATE TRIGGER full BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT, 'full'); END");
        std::fs::write(places.pages.join("oar.md"), "# Oar\n").unwrap();
        let now = folder.now().unwrap();
        assert_eq!(writer.follow(&places.pages, &now), Some(AFTER_FAILURE));
        assert_eq!(writer.said.len(), 2, "{:?}", writer.said);
    }

    #[test]
    fn a_search_does_not_wait_out_a_long_reading_of_the_words() {
        let (_dir, places) = made();
        std::fs::write(places.pages.join("keel.md"), "# Keel\n").unwrap();
        let (index, mut writer, known) = Index::open(&places);
        let folder = crate::folder::Folder::new(&places.pages, "", known);
        assert_eq!(writer.follow(&places.pages, &folder.now().unwrap()), None);
        let db = index.view().unwrap().db.clone();
        let asked = crate::Search {
            words: "keell of".into(),
            ..Default::default()
        };
        let search = || {
            let view = index.view().unwrap();
            view.search(&places.pages, &asked, None).unwrap()
        };
        assert_eq!(search().found.len(), 1);
        // Many pages came since the words were read, and a thread reads them.
        while db.is_reading.swap(true, Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
        db.writes.fetch_add(MANY, Ordering::SeqCst);
        let answer = search();
        assert_eq!(answer.found.len(), 0);
        assert_eq!(answer.unmended, ["keell"]);
        db.is_reading.store(false, Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs(20);
        while !search().unmended.is_empty() {
            assert!(Instant::now() < until, "never read");
        }
        assert_eq!(search().found.len(), 1);
    }

    #[test]
    fn an_index_that_ends_does_not_wait_for_a_search_that_waits_for_words() {
        let (_dir, places) = made();
        std::fs::write(places.pages.join("keel.md"), "# Keel\n").unwrap();
        let (index, mut writer, known) = Index::open(&places);
        let folder = crate::folder::Folder::new(&places.pages, "", known);
        assert_eq!(writer.follow(&places.pages, &folder.now().unwrap()), None);
        let db = index.view().unwrap().db.clone();
        while db.is_reading.swap(true, Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
        *lock(&db.words) = None;
        let (begun, begins) = mpsc::channel();
        thread::scope(|scope| {
            let search = scope.spawn(|| {
                db.read(|read| {
                    begun.send(()).unwrap();
                    db.words(read, false)
                })
            });
            begins.recv().unwrap();
            db.end();
            assert!(search.join().unwrap().is_err());
        });
    }

    #[test]
    fn damage_met_while_the_words_are_read_reaches_the_search() {
        let (_dir, places) = made();
        std::fs::write(places.pages.join("keel.md"), "# Keel\n").unwrap();
        let (index, mut writer, known) = Index::open(&places);
        let folder = crate::folder::Folder::new(&places.pages, "", known);
        assert_eq!(writer.follow(&places.pages, &folder.now().unwrap()), None);
        let db = index.view().unwrap().db.clone();
        while db.is_reading.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
        *lock(&db.words) = None;
        db.writes.fetch_add(MANY, Ordering::SeqCst);
        Connection::open(places.index.join(FILE))
            .unwrap()
            .execute_batch("DROP TABLE page_word")
            .unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while db.read(|read| db.words(read, false)).is_ok() {
            assert!(Instant::now() < until, "never told");
        }
    }

    #[test]
    fn a_start_that_finds_no_words_reads_them_before_they_are_asked_for() {
        let (_dir, places) = made();
        std::fs::write(places.pages.join("keel.md"), "# Keel\n").unwrap();
        let (index, mut writer, known) = Index::open(&places);
        let folder = crate::folder::Folder::new(&places.pages, "", known);
        assert_eq!(writer.follow(&places.pages, &folder.now().unwrap()), None);
        drop((index, writer));
        let (_index, writer, _) = Index::open(&places);
        let db = writer.open.as_ref().unwrap().readers.clone();
        let until = Instant::now() + Duration::from_secs(20);
        while db.words.lock().unwrap().is_none() || db.is_reading.load(Ordering::SeqCst) {
            assert!(Instant::now() < until, "never read");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn an_index_that_failed_is_tried_again() {
        let (_dir, places) = made();
        std::fs::write(places.pages.join("keel.md"), "# Keel\n").unwrap();
        std::fs::write(&places.index, "in the way").unwrap();
        let (index, mut writer, known) = Index::open(&places);
        let folder = crate::folder::Folder::new(&places.pages, "", known);
        let now = folder.now().unwrap();
        for _ in 0..3 {
            assert_eq!(writer.follow(&places.pages, &now), Some(AFTER_FAILURE));
        }
        assert!(index.view().is_err());
        // It was never there, so nothing is said to be damaged.
        assert_eq!(writer.said.len(), 1, "{:?}", writer.said);
        std::fs::remove_file(&places.index).unwrap();
        assert_eq!(writer.follow(&places.pages, &now), None);
        assert!(index.view().is_ok());
    }
}
