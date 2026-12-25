//! The desk's own copies of what was shown: each file once, named by what
//! is in it (its SHA-256), so an old ask shows what the user saw whatever
//! became of the file it was posted from.
//!
//! A copy is written and synced in the data folder first. When the user
//! keeps copies elsewhere (another drive), it is moved there afterwards, and
//! waits in the data folder while that is away: posting never needs it.
//! Where a copy is says what is left to do, so nothing else is recorded.
//!
//! A copy comes before the ask or answer that names it, and is cleared away
//! ([`Copies::clear`]) when a day later still none does.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use ahjo_core::Error;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::Patient;

/// The folder in the data folder, and the file beside it that says which
/// folder elsewhere is this desk's.
pub(crate) const NEAR: &str = "media";
const ELSEWHERE: &str = "media.json";
/// The file in the folder elsewhere that says whose it is. A drive that is
/// not there may leave an empty folder in its place, which lacks this.
const MARKER: &str = "ahjo-desk-media";
/// How long a copy may wait for the ask or answer that names it.
const UNNAMED: Duration = Duration::from_secs(24 * 60 * 60);
/// How the name of a copy that has not arrived whole starts.
pub(crate) const PART: &str = ".part-";

/// Which folder elsewhere is this desk's.
#[derive(Deserialize, Serialize)]
struct Elsewhere {
    id: String,
    /// Copies may be in it.
    used: bool,
}

/// A file as it was when its content was last read.
type State = (PathBuf, u64, Option<SystemTime>, (u64, i64, i64));

/// When each copy last came or was asked for. Whoever is told that a copy is
/// here may be about to name it, however old it is.
type Wanted = Arc<Mutex<HashMap<String, SystemTime>>>;

/// One dated ahead of this clock has not waited a day.
fn is_old(at: SystemTime) -> bool {
    at.elapsed().is_ok_and(|since| since > UNNAMED)
}

fn wanted(all: &Wanted) -> MutexGuard<'_, HashMap<String, SystemTime>> {
    all.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Copies {
    near: PathBuf,
    record: PathBuf,
    far: Option<PathBuf>,
    /// The copies read and found to be what they are named for.
    sound: Mutex<HashMap<String, State>>,
    wanted: Wanted,
    /// One move at a time.
    moving: Mutex<()>,
    /// The server stops: what still waits is moved after the next start.
    ending: AtomicBool,
}

/// What [`Copies::move_waiting`] left.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    pub copies: usize,
    /// Why they wait.
    pub why: String,
}

impl Copies {
    /// The copies in the data folder `data`, and in `far` if the user keeps
    /// them there: a folder that must be there, as the desk never makes it.
    pub fn open(data: &Path, far: Option<PathBuf>) -> Result<Copies, Error> {
        let near = data.join(NEAR);
        fs::create_dir_all(&near).map_err(failed)?;
        // What a stopped server was still receiving.
        for entry in fs::read_dir(&near).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            if entry.file_name().to_string_lossy().starts_with(PART) {
                fs::remove_file(entry.path()).map_err(failed)?;
            }
        }
        Ok(Copies {
            near,
            record: data.join(ELSEWHERE),
            far,
            sound: Mutex::default(),
            wanted: Wanted::default(),
            moving: Mutex::default(),
            ending: AtomicBool::new(false),
        })
    }

    /// Has a move end after the copy it is at, as a server that stops waits
    /// for it, and hundreds may be on their way to a slow disk.
    pub fn end(&self) {
        self.ending.store(true, Ordering::Relaxed);
    }

    /// Which of these are not held, or no longer what they were: to be sent.
    pub fn missing(&self, hashes: &[String]) -> Vec<String> {
        let is_missing = |hash: &&String| self.find(hash).is_err();
        hashes.iter().filter(is_missing).cloned().collect()
    }

    /// The copy named `hash`, once its content is seen to be that: where it
    /// is, and open, as it may be moved from there at any time.
    pub fn find(&self, hash: &str) -> Result<(PathBuf, File), Error> {
        if !is_hash(hash) {
            return Err(Error::new("no_copy", format!("{hash} names no copy")));
        }
        // Before it is looked for: from here on it is not cleared away.
        wanted(&self.wanted).insert(hash.to_owned(), SystemTime::now());
        let mut changed = None;
        let mut look = |folder: &Path| {
            let path = place(folder, hash);
            match self.sound(hash, &path) {
                Ok(Some(file)) => Ok(Some((path, file))),
                Ok(None) => {
                    changed = Some(path);
                    Ok(None)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(failed(error)),
            }
        };
        if let Some(found) = look(&self.near)? {
            return Ok(found);
        }
        // Only now: one that moves is there before it goes from here.
        let far = self.far();
        if let Ok(Some(folder)) = &far
            && let Some(found) = look(folder)?
        {
            return Ok(found);
        }
        if let Some(path) = changed {
            return Err(Error::new(
                "changed_copy",
                format!("The desk's copy {} is not what was posted", path.display()),
            ));
        }
        Err(match far {
            Err(why) => Error::new("media_away", why),
            Ok(_) => Error::new("no_copy", format!("The desk holds no copy {hash}")),
        })
    }

    /// Starts a copy of a file, whose content should have this hash if who
    /// sends it could tell.
    pub fn receive(&self, hash: Option<&str>) -> Result<Incoming, Error> {
        if let Some(hash) = hash
            && !is_hash(hash)
        {
            return Err(Error::new("bad_copy", format!("{hash} is no SHA-256")));
        }
        let part = tempfile::Builder::new()
            .prefix(PART)
            .tempfile_in(&self.near);
        Ok(Incoming {
            part: part.map_err(failed)?,
            read: Sha256::new(),
            hash: hash.map(str::to_owned),
            near: self.near.clone(),
            wanted: self.wanted.clone(),
        })
    }

    /// Moves every copy in the data folder to the folder elsewhere, if there
    /// is one, and says what still waits.
    pub fn move_waiting(&self) -> Result<Waiting, Error> {
        if self.far.is_none() {
            return Ok(Waiting::default());
        }
        let _one = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut copies, mut why) = (0, String::new());
        for copy in all(&self.near) {
            let copy = copy.map_err(failed)?;
            if self.ending.load(Ordering::Relaxed) {
                copies += 1;
                "the desk is stopping".clone_into(&mut why);
                continue;
            }
            let moved = (self.claim()).and_then(|far| self.move_one(&copy, &far));
            if let Err(error) = moved {
                copies += 1;
                why = error;
            }
        }
        Ok(Waiting { copies, why })
    }

    fn move_one(&self, copy: &Path, far: &Path) -> Result<(), String> {
        let said = |error: io::Error| format!("{}: {error}", far.display());
        let hash = copy.file_name().unwrap_or_default().to_string_lossy();
        let to = place(far, &hash);
        if !matches!(self.sound(&hash, &to), Ok(Some(_))) {
            let mut from = File::open(copy).map_err(said)?;
            if !put(&mut from, &hash, far).map_err(said)? {
                // Kept, so that what is left of it can be looked at.
                return Err(format!("{} is not what was posted", copy.display()));
            }
        }
        fs::remove_file(copy).map_err(said)
    }

    /// Removes the copies that came after `first`, that none of `named` names
    /// and that nobody sent or asked for within a day, and says how many.
    /// `named` is read before this is called: what an ask names since was
    /// asked for as it was posted. Those in a folder that is away stay until
    /// a later time.
    pub(crate) fn clear(&self, named: &HashSet<String>, first: SystemTime) -> Result<usize, Error> {
        let _one = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        let mut cleared = 0;
        for folder in [Some(self.near.clone()), self.far().ok().flatten()] {
            for copy in folder.iter().flat_map(|folder| all(folder)) {
                let copy = copy.map_err(failed)?;
                let hash = copy.file_name().unwrap_or_default().to_string_lossy();
                if is_hash(&hash) && !named.contains(&*hash) {
                    cleared += usize::from(self.clear_one(&hash, &copy, first).map_err(failed)?);
                }
            }
        }
        wanted(&self.wanted).retain(|_, at| !is_old(*at));
        Ok(cleared)
    }

    fn clear_one(&self, hash: &str, copy: &Path, first: SystemTime) -> io::Result<bool> {
        // Held until it is gone: whoever asks for it next is told it is.
        let wanted = wanted(&self.wanted);
        let came = fs::metadata(copy)?.modified()?;
        let is_wanted = wanted.get(hash).is_some_and(|at| !is_old(*at));
        if came < first || !is_old(came) || is_wanted {
            return Ok(false);
        }
        fs::remove_file(copy)?;
        Ok(true)
    }

    /// The folder elsewhere, if there is one, or why it cannot be used now.
    fn far(&self) -> Result<Option<PathBuf>, String> {
        let Some(far) = &self.far else {
            return Ok(None);
        };
        let shown = far.display();
        let ours = self.ours()?;
        match fs::read_to_string(far.join(MARKER)) {
            Ok(id) if ours.as_ref().is_some_and(|ours| ours.id == id) => Ok(Some(far.clone())),
            Ok(_) => Err(format!("{shown} holds another desk's media")),
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(format!("{shown}: {error}"))
            }
            Err(_) if !far.is_dir() => Err(format!("{shown} is not there")),
            Err(_) if ours.is_some_and(|ours| ours.used) => {
                Err(format!("{shown} does not hold this desk's media"))
            }
            // New: there is nothing in it to find.
            Err(_) => Ok(None),
        }
    }

    /// The folder elsewhere, marked as this desk's.
    fn claim(&self) -> Result<PathBuf, String> {
        if let Some(far) = self.far()? {
            return Ok(far);
        }
        let far = self.far.clone().ok_or("no folder is named")?;
        let said = |error: io::Error| format!("{}: {error}", far.display());
        // Named here first: a marker nobody here knows would lock it out.
        let mut ours = match self.ours()? {
            Some(ours) => ours,
            None => Elsewhere {
                id: new_id().map_err(said)?,
                used: false,
            },
        };
        self.keep(&ours)?;
        written(&far.join(MARKER), ours.id.as_bytes()).map_err(said)?;
        ours.used = true;
        self.keep(&ours)?;
        Ok(far)
    }

    fn ours(&self) -> Result<Option<Elsewhere>, String> {
        let said = |error: String| format!("{}: {error}", self.record.display());
        match fs::read(&self.record) {
            Ok(text) => {
                (serde_json::from_slice(&text).map(Some)).map_err(|error| said(error.to_string()))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(said(error.to_string())),
        }
    }

    fn keep(&self, ours: &Elsewhere) -> Result<(), String> {
        let text = serde_json::to_vec(ours).map_err(|error| error.to_string())?;
        written(&self.record, &text).map_err(|error| format!("{}: {error}", self.record.display()))
    }

    /// The file at `path`, if it holds what `hash` names. It is read again
    /// only when it was written to or replaced since it was read before.
    fn sound(&self, hash: &str, path: &Path) -> io::Result<Option<File>> {
        let mut file = File::open(path)?;
        let state = state(path, &file.metadata()?);
        let known = || self.sound.lock().unwrap_or_else(PoisonError::into_inner);
        if known().get(hash) == Some(&state) {
            return Ok(Some(file));
        }
        if read(&mut file, &mut io::sink())? != hash {
            return Ok(None);
        }
        file.rewind()?;
        known().insert(hash.to_owned(), state);
        Ok(Some(file))
    }
}

fn state(path: &Path, about: &fs::Metadata) -> State {
    // Writing to a file changes this, whatever its times are set to.
    #[cfg(unix)]
    let changed = {
        use std::os::unix::fs::MetadataExt;
        (about.ino(), about.ctime(), about.ctime_nsec())
    };
    #[cfg(not(unix))]
    let changed = (0, 0, 0);
    (path.to_owned(), about.len(), about.modified().ok(), changed)
}

/// A copy that is arriving. Dropped before its end, nothing is left of it.
pub struct Incoming {
    part: NamedTempFile,
    read: Sha256,
    hash: Option<String>,
    near: PathBuf,
    wanted: Wanted,
}

impl Incoming {
    /// Keeps it, if all of it came, under the hash it answers.
    pub fn finish(self) -> Result<String, Error> {
        let came = hex(&self.read.finalize());
        if let Some(hash) = &self.hash
            && came != *hash
        {
            let why = format!("What came is {came}, not {hash}: send it again");
            return Err(Error::new("bad_copy", why));
        }
        let place = place(&self.near, &came);
        let folder = place.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder).map_err(failed)?;
        self.part.as_file().sync_all().map_err(failed)?;
        // First: one like it that waited long is then not cleared away.
        wanted(&self.wanted).insert(came.clone(), SystemTime::now());
        (self.part.persist(&place)).map_err(|error| failed(error.error))?;
        synced(folder)
            .and_then(|()| synced(folder.parent().unwrap_or(folder)))
            .map_err(failed)?;
        Ok(came)
    }
}

impl Write for Incoming {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.part.write(bytes)?;
        self.read.update(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.part.flush()
    }
}

/// Every file in the folders [`place`] makes in `folder`.
fn all(folder: &Path) -> Vec<io::Result<PathBuf>> {
    let paths = |folder: &Path| match fs::read_dir(folder) {
        Ok(entries) => entries.map(|entry| Ok(entry?.path())).collect(),
        Err(error) => vec![Err(error)],
    };
    let within = |entry: io::Result<PathBuf>| match entry {
        Ok(path) if path.is_dir() => paths(&path),
        Ok(_) => Vec::new(),
        Err(error) => vec![Err(error)],
    };
    paths(folder).into_iter().flat_map(within).collect()
}

/// Writes what `from` holds to its place in `folder`, whole or not at all.
/// False, and nothing is written, when it is not what `hash` names.
pub(crate) fn put(from: &mut File, hash: &str, folder: &Path) -> io::Result<bool> {
    let place = place(folder, hash);
    let within = place.parent().unwrap_or(folder);
    fs::create_dir_all(within)?;
    let mut part = NamedTempFile::with_prefix_in(PART, within)?;
    if read(from, &mut part)? != hash {
        return Ok(false);
    }
    part.as_file().sync_all()?;
    part.persist(&place).map_err(|error| error.error)?;
    synced(within)?;
    synced(folder)?;
    Ok(true)
}

/// The SHA-256 of what `from` holds, written to `to` as it is read.
pub fn read(from: &mut impl Read, to: &mut impl Write) -> io::Result<String> {
    let mut from = Patient(from);
    let mut hash = Sha256::new();
    let mut piece = vec![0; 256 << 10];
    loop {
        match from.read(&mut piece)? {
            0 => return Ok(hex(&hash.finalize())),
            count => {
                hash.update(&piece[..count]);
                to.write_all(&piece[..count])?;
            }
        }
    }
}

pub(crate) fn is_hash(text: &str) -> bool {
    let is_digit = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    text.len() == 64 && text.bytes().all(is_digit)
}

/// In a folder by its first letters: some file systems are slow with many
/// thousand files in one.
pub(crate) fn place(folder: &Path, hash: &str) -> PathBuf {
    folder.join(hash.get(..2).unwrap_or_default()).join(hash)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn new_id() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(hex(&bytes))
}

/// Writes a small file whole, or not at all.
pub(crate) fn written(path: &Path, text: &[u8]) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut part = NamedTempFile::with_prefix_in(PART, folder)?;
    part.write_all(text)?;
    part.as_file().sync_all()?;
    part.persist(path).map_err(|error| error.error)?;
    synced(folder)
}

/// A name in a folder outlives a power cut once the folder is synced.
pub(crate) fn synced(folder: &Path) -> io::Result<()> {
    match cfg!(unix) {
        true => File::open(folder)?.sync_all(),
        // Windows opens no folder as a file.
        false => Ok(()),
    }
}

fn failed(error: io::Error) -> Error {
    Error::new("store_failed", error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(copies: &Copies, text: &str) -> String {
        let hash = read(&mut text.as_bytes(), &mut io::sink()).unwrap();
        let mut coming = copies.receive(Some(&hash)).unwrap();
        coming.write_all(text.as_bytes()).unwrap();
        coming.finish().unwrap();
        hash
    }

    fn held(copies: &Copies, hash: &str) -> String {
        match copies.find(hash) {
            Ok((_, file)) => io::read_to_string(file).unwrap(),
            Err(error) => error.code,
        }
    }

    fn files(folder: &Path) -> usize {
        let count = |entry: io::Result<fs::DirEntry>| {
            let path = entry.unwrap().path();
            if path.is_dir() { files(&path) } else { 1 }
        };
        fs::read_dir(folder).unwrap().map(count).sum()
    }

    #[test]
    fn a_file_is_kept_once_and_only_whole() {
        let data = tempfile::tempdir().unwrap();
        let copies = Copies::open(data.path(), None).unwrap();
        let oak = post(&copies, "oak");
        assert_eq!((post(&copies, "oak"), files(data.path())), (oak.clone(), 1));
        assert_eq!(held(&copies, &oak), "oak");

        let elm = read(&mut &b"elm"[..], &mut io::sink()).unwrap();
        let mut cut = copies.receive(Some(&elm)).unwrap();
        cut.write_all(b"el").unwrap();
        assert_eq!(cut.finish().unwrap_err().code, "bad_copy");
        assert_eq!(copies.missing(&[oak.clone(), elm.clone()]), [elm]);
        assert!(copies.receive(Some("../../elm")).is_err() && copies.find("../elm").is_err());
        assert_eq!(files(data.path()), 1);
        // What a killed server leaves of one goes at the next start.
        fs::write(data.path().join("media/.part-x"), "el").unwrap();
        let copies = Copies::open(data.path(), None).unwrap();
        assert_eq!((files(data.path()), held(&copies, &oak)), (1, "oak".into()));
    }

    #[test]
    fn a_server_that_stops_leaves_what_waits_for_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let (data, drive) = (dir.path().join("data"), dir.path().join("drive"));
        fs::create_dir(&drive).unwrap();
        let open = || Copies::open(&data, Some(drive.clone())).unwrap();
        let copies = open();
        let oak = post(&copies, "oak");
        post(&copies, "elm");
        copies.end();
        assert_eq!(copies.move_waiting().unwrap().copies, 2);
        assert_eq!(held(&copies, &oak), "oak");

        let copies = open();
        assert_eq!(copies.move_waiting().unwrap(), Waiting::default());
        assert_eq!(
            (files(&data.join(NEAR)), held(&copies, &oak)),
            (0, "oak".into())
        );
    }

    #[test]
    fn a_changed_copy_is_never_given_and_a_new_one_mends_it() {
        let data = tempfile::tempdir().unwrap();
        let copies = Copies::open(data.path(), None).unwrap();
        let oak = post(&copies, "oak");
        assert_eq!(held(&copies, &oak), "oak");
        let (path, _) = copies.find(&oak).unwrap();
        fs::write(&path, "pine").unwrap();
        assert_eq!(held(&copies, &oak), "changed_copy");
        assert_eq!(copies.missing(std::slice::from_ref(&oak)).len(), 1);
        post(&copies, "oak");
        assert_eq!(held(&copies, &oak), "oak");
        // Not even one as long, with its time set back.
        #[cfg(unix)]
        {
            let then = fs::metadata(&path).unwrap().modified().unwrap();
            fs::write(&path, "elm").unwrap();
            let file = File::options().write(true).open(&path).unwrap();
            file.set_modified(then).unwrap();
            assert_eq!(held(&copies, &oak), "changed_copy");
        }
    }

    #[test]
    fn copies_wait_for_the_drive_they_belong_on() {
        let dir = tempfile::tempdir().unwrap();
        let (data, drive, away) = (
            dir.path().join("data"),
            dir.path().join("drive"),
            dir.path().join("away"),
        );
        let open = || Copies::open(&data, Some(drive.clone())).unwrap();
        let near = || files(&data.join("media"));
        let copies = open();
        let oak = post(&copies, "oak");
        let waits = copies.move_waiting().unwrap();
        assert_eq!(waits.copies, 1);
        assert!(waits.why.ends_with("is not there"), "{}", waits.why);
        assert_eq!(held(&copies, &oak), "oak");

        fs::create_dir(&drive).unwrap();
        let (_, reading) = copies.find(&oak).unwrap();
        assert_eq!(copies.move_waiting().unwrap(), Waiting::default());
        // Whoever was reading it reads on.
        assert_eq!(io::read_to_string(reading).unwrap(), "oak");
        assert_eq!((near(), held(&copies, &oak)), (0, "oak".into()));

        // The drive goes, and an empty folder is left in its place.
        fs::rename(&drive, &away).unwrap();
        fs::create_dir(&drive).unwrap();
        let copies = open();
        assert_eq!(held(&copies, &oak), "media_away");
        // The same file posted now is sent and shown again.
        let elm = post(&copies, "elm");
        post(&copies, "oak");
        assert_eq!(copies.move_waiting().unwrap().copies, 2);
        assert_eq!(
            (held(&copies, &elm), held(&copies, &oak)),
            ("elm".into(), "oak".into())
        );
        assert_eq!(files(&drive), 0);

        fs::remove_dir(&drive).unwrap();
        fs::rename(&away, &drive).unwrap();
        assert_eq!(copies.move_waiting().unwrap(), Waiting::default());
        // Two copies and the marker.
        assert_eq!(
            (near(), files(&drive), held(&copies, &elm)),
            (0, 3, "elm".into())
        );
        let other = Copies::open(&dir.path().join("other"), Some(drive.clone())).unwrap();
        post(&other, "ash");
        assert!(other.move_waiting().unwrap().why.contains("another desk's"));
    }
}
