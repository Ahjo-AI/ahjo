//! The file of vectors: one record for each part of each page. It is read
//! through for every question, in blocks, so a large brain's vectors need not
//! fit in memory. Each record says whose it is and checks itself, so one that
//! was half written, or whose page is half written, is made again.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::thread;

use sha2::{Digest, Sha256};

use crate::model::{MADE_BY, SIZE, Vector};

/// Raise it with any change to a record, or to what text a part is.
const FORMAT: &str = "ahjo brain vectors 1";
/// A record is whose it is and its check, then its vector.
const HEAD: usize = 64;
const RECORD: usize = HEAD + SIZE;
/// How many records are read at once.
const BLOCK: usize = 512;
/// On how many threads at most, and how many records are worth one more.
const MOST_THREADS: usize = 4;
const WORTH_A_THREAD: usize = 20_000;

/// A hash of a name or a text. Zero names nothing.
pub type Key = u128;

pub fn key(of: &str) -> Key {
    let digest = Sha256::digest(of.as_bytes());
    u128::from_le_bytes(std::array::from_fn(|at| digest[at])).max(1)
}

/// One part of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub page: Key,
    /// Of the page's file as it was read.
    pub stamp: Key,
    pub text: Key,
    /// Its place in the page, and of how many.
    pub at: u32,
    pub of: u32,
}

impl Part {
    fn record(&self, vector: &Vector) -> [u8; RECORD] {
        let mut record = [0; RECORD];
        record[..16].copy_from_slice(&self.page.to_le_bytes());
        record[16..32].copy_from_slice(&self.stamp.to_le_bytes());
        record[32..48].copy_from_slice(&self.text.to_le_bytes());
        record[48..52].copy_from_slice(&self.at.to_le_bytes());
        record[52..56].copy_from_slice(&self.of.to_le_bytes());
        for (to, one) in record[HEAD..].iter_mut().zip(vector) {
            *to = one.cast_unsigned();
        }
        let check = check(&record);
        record[56..HEAD].copy_from_slice(&check);
        record
    }

    /// None for a record that holds nothing, or is not whole.
    fn read(record: &[u8; RECORD]) -> Option<Part> {
        let key = |from| Key::from_le_bytes(std::array::from_fn(|at| record[from + at]));
        let number = |from| u32::from_le_bytes(std::array::from_fn(|at| record[from + at]));
        let part = Part {
            page: key(0),
            stamp: key(16),
            text: key(32),
            at: number(48),
            of: number(52),
        };
        (part.page != 0 && record[56..HEAD] == check(record)).then_some(part)
    }
}

fn check(record: &[u8; RECORD]) -> [u8; 8] {
    let mut digest = Sha256::new();
    digest.update(&record[..56]);
    digest.update(&record[HEAD..]);
    let digest = digest.finalize();
    std::array::from_fn(|at| digest[at])
}

/// The file, and whose each record is.
pub struct Vectors {
    file: File,
    /// The page of each record, or zero for one that is free.
    pages: Vec<Key>,
    free: Vec<u32>,
    held: HashMap<Key, Held>,
}

/// What is held of a page.
#[derive(Clone, Debug, Default)]
struct Held {
    /// Zero when its parts are not all there, or of another file.
    stamp: Key,
    records: Vec<u32>,
}

impl Vectors {
    /// Opens the file at `path`. What was made otherwise, or is damaged, is
    /// taken as free.
    pub fn open(path: &Path) -> io::Result<Vectors> {
        let file = (OpenOptions::new())
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let mut first = [0; RECORD];
        let made_by = format!("{FORMAT} {MADE_BY}");
        first[..made_by.len()].copy_from_slice(made_by.as_bytes());
        let mut is = [0; RECORD];
        if read_at(&file, &mut is, 0).is_err() || is != first {
            file.set_len(0)?;
            write_at(&file, &first, 0)?;
        }
        let many = (file.metadata()?.len() / RECORD as u64).saturating_sub(1) as usize;
        let mut all = Vectors {
            file,
            pages: vec![0; many],
            free: Vec::new(),
            held: HashMap::new(),
        };
        // As little of each as will do: a large brain has a million.
        let whose = |at, record: &[u8; RECORD]| match Part::read(record) {
            Some(part) => Some(Ok((part.page, part.at, at, part.of, part.stamp))),
            // What an earlier build left of a page that is gone.
            None => (record.iter().any(|byte| *byte != 0)).then_some(Err(at)),
        };
        let mut parts = Vec::with_capacity(many);
        for found in all.each(whose)? {
            for one in found.into_iter().flatten() {
                match one {
                    Ok(part) => parts.push(part),
                    Err(at) => write_at(&all.file, &[0; RECORD], place(at))?,
                }
            }
        }
        parts.sort_unstable_by_key(|(page, place, at, ..)| (*page, *place, *at));
        for parts in parts.chunk_by(|a, b| a.0 == b.0) {
            let (page, .., stamp) = parts[0];
            let is_whole = (parts.iter().zip(0..)).all(|((_, place, _, of, its), at)| {
                (*place, *of as usize, *its) == (at, parts.len(), stamp)
            });
            let held = Held {
                stamp: if is_whole { stamp } else { 0 },
                records: parts.iter().map(|(_, _, at, ..)| *at).collect(),
            };
            for at in &held.records {
                all.pages[*at as usize] = page;
            }
            all.held.insert(page, held);
        }
        all.free = (all.pages.iter().zip(0..))
            .filter(|(page, _)| **page == 0)
            .map(|(_, at)| at)
            .collect();
        Ok(all)
    }

    /// Whether all of `page` is held as its file was at `stamp`.
    pub fn is_held(&self, page: Key, stamp: Key) -> bool {
        stamp != 0 && self.held.get(&page).is_some_and(|held| held.stamp == stamp)
    }

    pub fn pages(&self) -> impl Iterator<Item = Key> {
        self.held.keys().copied()
    }

    /// The vectors held of `page`, by the texts they were made of.
    pub fn of(&self, page: Key) -> io::Result<HashMap<Key, Vector>> {
        let mut found = HashMap::new();
        for at in self.held.get(&page).map_or(&[][..], |held| &held.records) {
            let mut record = [0; RECORD];
            read_at(&self.file, &mut record, place(*at))?;
            if let Some(part) = Part::read(&record) {
                let vector = std::array::from_fn(|at| record[HEAD + at].cast_signed());
                found.insert(part.text, vector);
            }
        }
        Ok(found)
    }

    /// Makes `parts` all that is held of their page. The new are written
    /// before the old are freed, so a crash leaves either, or a page that is
    /// not whole.
    pub fn put(&mut self, page: Key, stamp: Key, parts: &[(Key, Vector)]) -> io::Result<()> {
        let old = self.held.remove(&page).unwrap_or_default();
        let mut held = Held {
            stamp: 0,
            records: Vec::with_capacity(parts.len()),
        };
        let mut write = || -> io::Result<()> {
            for (at, (text, vector)) in (0..).zip(parts) {
                let part = Part {
                    page,
                    stamp,
                    text: *text,
                    at,
                    of: parts.len() as u32,
                };
                let to = match self.free.pop() {
                    Some(free) => free,
                    None => {
                        self.pages.push(0);
                        self.pages.len() as u32 - 1
                    }
                };
                // Kept also if it fails: it is then known as half written.
                self.pages[to as usize] = page;
                held.records.push(to);
                write_at(&self.file, &part.record(vector), place(to))?;
            }
            Ok(())
        };
        let written = write();
        match &written {
            Ok(()) => held.stamp = stamp,
            Err(_) => {
                held.records.extend(old.records);
                self.held.insert(page, held);
                return written;
            }
        }
        self.held.insert(page, held);
        self.free(old)
    }

    pub fn forget(&mut self, page: Key) -> io::Result<()> {
        let held = self.held.remove(&page).unwrap_or_default();
        self.free(held)
    }

    fn free(&mut self, held: Held) -> io::Result<()> {
        for at in held.records {
            self.pages[at as usize] = 0;
            self.free.push(at);
            // All of it: a vector says much of the text it was made from.
            write_at(&self.file, &[0; RECORD], place(at))?;
        }
        Ok(())
    }

    /// The pages nearest to `asked`, the nearest first, each with the part
    /// that is: up to `most` of those that `is_asked`.
    pub fn nearest(
        &self,
        asked: &Vector,
        most: usize,
        is_asked: impl Fn(Key) -> bool,
    ) -> io::Result<Vec<(Key, u32)>> {
        let near = self.each(|at, record| {
            let page = self.pages[at as usize];
            (page != 0).then(|| (dot(asked, &record[HEAD..]), at))
        })?;
        let mut near: Vec<(i32, u32)> = near.into_iter().flatten().flatten().collect();
        let by = |a: &(i32, u32), b: &(i32, u32)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
        // A page has several parts and some are not asked for, so more than
        // `most` are put in order, and the rest only when those do not do.
        let mut found: Vec<(Key, u32)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let (mut from, mut many) = (0, most * 8);
        while from < near.len() && found.len() < most {
            let rest = &mut near[from..];
            let many_now = many.min(rest.len());
            if many_now < rest.len() {
                rest.select_nth_unstable_by(many_now, by);
            }
            rest[..many_now].sort_unstable_by(by);
            for (_, at) in &rest[..many_now] {
                let page = self.pages[*at as usize];
                if found.len() < most && seen.insert(page) && is_asked(page) {
                    let mut record = [0; RECORD];
                    read_at(&self.file, &mut record, place(*at))?;
                    let part = Part::read(&record).filter(|part| part.page == page);
                    found.extend(part.map(|part| (page, part.at)));
                }
            }
            from += many_now;
            many *= 8;
        }
        Ok(found)
    }

    /// Reads every record, on several threads when there are many: what each
    /// thread found, in order.
    fn each<T: Send>(
        &self,
        of: impl Fn(u32, &[u8; RECORD]) -> T + Sync,
    ) -> io::Result<Vec<Vec<T>>> {
        let many = self.pages.len();
        let threads = thread::available_parallelism().map_or(1, |cores| cores.get());
        let threads = (many / WORTH_A_THREAD + 1).min(threads).min(MOST_THREADS);
        let read = |from: usize, to: usize| -> io::Result<Vec<T>> {
            let mut found = Vec::with_capacity(to - from);
            let mut block = vec![0; RECORD * BLOCK.min(to - from)];
            let mut at = from;
            while at < to {
                let now = BLOCK.min(to - at);
                let block = &mut block[..now * RECORD];
                read_at(&self.file, block, place(at as u32))?;
                let records = block.as_chunks::<RECORD>().0;
                found.extend(records.iter().zip(at as u32..).map(|(one, at)| of(at, one)));
                at += now;
            }
            Ok(found)
        };
        if threads == 1 {
            return Ok(vec![read(0, many)?]);
        }
        thread::scope(|scope| {
            let running: Vec<_> = (0..threads)
                .map(|one| {
                    let read = &read;
                    scope.spawn(move || read(many * one / threads, many * (one + 1) / threads))
                })
                .collect();
            (running.into_iter())
                .map(|one| {
                    one.join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect()
        })
    }
}

/// Where a record is: after the first, which says what made the file.
/// Whether a record of the file at `path` is of `page`; none when there is no
/// file. What was written to it is on the disk once this returns.
pub fn holds(path: &Path, page: Key) -> io::Result<bool> {
    let file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    file.sync_all()?;
    let mut records = io::BufReader::with_capacity(BLOCK * RECORD, file);
    let mut record = [0; RECORD];
    loop {
        match io::Read::read_exact(&mut records, &mut record) {
            Ok(()) if record[..16] == page.to_le_bytes() => return Ok(true),
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(error) => return Err(error),
        }
    }
}

fn place(at: u32) -> u64 {
    (u64::from(at) + 1) * RECORD as u64
}

fn dot(a: &Vector, b: &[u8]) -> i32 {
    (a.iter().zip(b))
        .map(|(a, b)| i32::from(i16::from(*a) * i16::from(b.cast_signed())))
        .sum()
}

#[cfg(unix)]
fn read_at(file: &File, to: &mut [u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, to, at)
}

#[cfg(unix)]
fn write_at(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, bytes, at)
}

#[cfg(windows)]
fn read_at(file: &File, mut to: &mut [u8], mut at: u64) -> io::Result<()> {
    while !to.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, to, at)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            many => (to, at) = (&mut to[many..], at + many as u64),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn write_at(file: &File, mut bytes: &[u8], mut at: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        let many = std::os::windows::fs::FileExt::seek_write(file, bytes, at)?;
        (bytes, at) = (&bytes[many..], at + many as u64);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vector(of: i8) -> Vector {
        std::array::from_fn(|at| if at == of as usize { 100 } else { 1 })
    }

    #[test]
    fn what_was_written_is_there_again_and_what_is_torn_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("vectors");
        let [oak, ash, elm] = ["oak", "ash", "elm"].map(key);
        let mut all = Vectors::open(&file).unwrap();
        let parts = |of: &[i8]| -> Vec<(Key, Vector)> {
            (of.iter())
                .map(|one| (key(&one.to_string()), vector(*one)))
                .collect()
        };
        all.put(oak, 7, &parts(&[1, 2])).unwrap();
        all.put(ash, 7, &parts(&[3])).unwrap();
        all.put(elm, 7, &parts(&[4])).unwrap();
        all.put(oak, 8, &parts(&[1, 5, 6])).unwrap();
        assert!(holds(&file, elm).unwrap());
        all.forget(elm).unwrap();
        // Nothing of its vector is left, nor of one an earlier build freed.
        assert!(!holds(&file, elm).unwrap());
        let has = |of| {
            let vector: Vec<u8> = vector(of).iter().map(|one| one.cast_unsigned()).collect();
            let bytes = std::fs::read(&file).unwrap();
            bytes.windows(SIZE).any(|some| some == vector)
        };
        assert!(has(3) && !has(4));
        let freed = all.free[0];
        write_at(&all.file, &[4; SIZE], place(freed) + HEAD as u64).unwrap();
        let length = std::fs::metadata(&file).unwrap().len();
        let mut all = Vectors::open(&file).unwrap();
        let mut record = [1; RECORD];
        read_at(&all.file, &mut record, place(freed)).unwrap();
        assert_eq!(record, [0; RECORD]);
        assert!(all.is_held(oak, 8) && all.is_held(ash, 7));
        assert!(!all.is_held(oak, 7) && !all.is_held(elm, 7));
        assert_eq!(all.of(oak).unwrap().len(), 3);
        let near = |all: &Vectors, of| all.nearest(&vector(of), 2, |_| true).unwrap();
        assert_eq!(near(&all, 6)[0], (oak, 2));
        assert_eq!(near(&all, 3)[0], (ash, 0));
        let others = all.nearest(&vector(3), 2, |page| page != ash).unwrap();
        assert_eq!(others.len(), 1);
        // Freed records are used again.
        all.put(elm, 9, &parts(&[4])).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().len(), length);

        // A part that is half written is no part, and its page is not whole.
        let torn = all.held[&oak].records[1];
        write_at(&all.file, &[9; 20], place(torn) + HEAD as u64).unwrap();
        let all = Vectors::open(&file).unwrap();
        assert!(!all.is_held(oak, 8) && all.is_held(ash, 7) && all.is_held(elm, 9));
        assert_eq!(all.of(oak).unwrap().len(), 2);

        // A file of something else is begun again.
        std::fs::write(&file, "not vectors").unwrap();
        assert_eq!(Vectors::open(&file).unwrap().pages().count(), 0);
    }
}
