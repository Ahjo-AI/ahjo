//! What was typed and is not in the brain yet, kept in a file beside the
//! app's cache: a crash, a refusal or a brain that is away loses nothing.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// An unsaved page, kept in the app's cache.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Draft {
    pub path: String,
    /// The text the draft was begun from.
    pub base: String,
    /// The version that text was. None: the draft was begun as a new page, or
    /// kept by an app that did not keep versions.
    #[serde(default)]
    pub version: Option<String>,
    pub text: String,
    /// It was typed in a page, which goes to the brain by itself: one found
    /// at a start is what a crash or a brain that was away left.
    #[serde(default)]
    pub goes_by_itself: bool,
}

/// Where a page's draft is kept by the run of the app called `run`. Two that
/// are open at once each have a draft of their own.
fn draft_file(cache: &Path, path: &str, run: &str) -> PathBuf {
    let page = path.replace(['/', '\\'], "__");
    cache.join("drafts").join(format!("{page}~{run}.json"))
}

fn lock_file(cache: &Path, run: &str) -> PathBuf {
    cache.join("drafts").join(format!("{run}.lock"))
}

/// This run's name among the drafts in `cache`. It holds a lock under that
/// name for as long as it lasts, so another can tell whether its drafts are
/// still being written; the system lets go of it also after a crash.
fn this_run(cache: &Path) -> String {
    static RUNS: Mutex<BTreeMap<PathBuf, (String, Option<File>)>> = Mutex::new(BTreeMap::new());
    let mut runs = RUNS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((name, _)) = runs.get(cache) {
        return name.clone();
    }
    let name = format!("{}-{}", std::process::id(), millis());
    let lock = hold(cache, &name, File::lock);
    if let Err(err) = &lock {
        log::warn!("another run of the app may take over the drafts of this one: {err}");
    }
    runs.insert(cache.to_owned(), (name.clone(), lock.ok()));
    name
}

/// Takes the lock of the run called `name`, which is there only once it is
/// held. On a disk that has no locks it says so in words.
fn hold(
    cache: &Path,
    name: &str,
    locks: impl Fn(&File) -> std::io::Result<()>,
) -> std::io::Result<File> {
    let file = lock_file(cache, name);
    std::fs::create_dir_all(cache.join("drafts"))?;
    let new = file.with_extension("lock-new");
    let lock = File::create(&new)?;
    let held = locks(&lock);
    if let Err(err) = &held {
        std::fs::write(&new, format!("not locked: {err}"))?;
    }
    std::fs::rename(new, file)?;
    held.map(|()| lock)
}

/// Whether the run called `name` is still open. Where that cannot be told,
/// it is taken to be.
fn is_open(cache: &Path, name: &str) -> bool {
    match File::open(lock_file(cache, name)) {
        Ok(lock) => {
            let is_told_by_it = lock.metadata().is_ok_and(|it| it.len() == 0);
            !is_told_by_it || lock.try_lock().is_err()
        }
        Err(err) => err.kind() != ErrorKind::NotFound,
    }
}

/// The drafts of this run and of those that have ended, with their files.
/// The locks of those that left none go.
fn free(cache: &Path) -> Vec<(PathBuf, Draft)> {
    let own = this_run(cache);
    let files = std::fs::read_dir(cache.join("drafts"));
    let files: Vec<PathBuf> = (files.into_iter().flatten().flatten())
        .map(|file| file.path())
        .collect();
    let is = |file: &Path, kind: &str| file.extension().is_some_and(|it| it == kind);
    let stem = |file: &Path| Some(file.file_stem()?.to_str()?.to_owned());
    let mut open: BTreeMap<String, bool> = BTreeMap::new();
    let mut drafts = vec![];
    for file in files.iter().filter(|file| is(file, "json")) {
        // One kept by an app before runs had names is nobody's.
        let run = stem(file).and_then(|stem| Some(stem.rsplit_once('~')?.1.to_owned()));
        if let Some(run) = run.filter(|run| *run != own)
            && *(open.entry(run)).or_insert_with_key(|run| is_open(cache, run))
        {
            continue;
        }
        let draft = std::fs::read(file).ok();
        if let Some(draft) = draft.and_then(|it| serde_json::from_slice(&it).ok()) {
            drafts.push((file.clone(), draft));
        }
    }
    for file in files.iter().filter(|file| is(file, "lock")) {
        let run = stem(file).unwrap_or_default();
        if run != own && !open.contains_key(&run) && !is_open(cache, &run) {
            let _ = std::fs::remove_file(file);
        }
    }
    drafts
}

/// The draft of the page at `path`: this run's, or the newest that a run
/// that ended left, which is this one's from now on.
pub fn read_draft(cache: &Path, path: &str) -> Option<Draft> {
    let own = draft_file(cache, path, &this_run(cache));
    if !own.exists() {
        let left = free(cache).into_iter().filter(|(_, d)| d.path == path);
        let (left, _) = left.max_by_key(|(file, _)| {
            let at = std::fs::metadata(file).and_then(|it| it.modified());
            at.unwrap_or(std::time::UNIX_EPOCH)
        })?;
        std::fs::rename(left, &own).ok()?;
    }
    let bytes = std::fs::read(own).ok()?;
    (serde_json::from_slice::<Draft>(&bytes).ok()).filter(|d| d.path == path)
}

pub fn keep_draft(cache: &Path, draft: &Draft) -> std::io::Result<()> {
    write_draft(&draft_file(cache, &draft.path, &this_run(cache)), draft)
}

fn write_draft(file: &Path, draft: &Draft) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json-new");
    std::fs::write(&tmp, serde_json::to_vec(draft)?)?;
    std::fs::rename(&tmp, file)
}

/// Forgets this run's draft of the page at `path`.
pub fn drop_draft(cache: &Path, path: &str) {
    let _ = std::fs::remove_file(draft_file(cache, path, &this_run(cache)));
}

/// The writes of one editor's drafts, in the order they were asked for: one
/// that comes after a newer one does nothing.
#[derive(Clone, Default)]
pub struct Turns {
    asked: u64,
    done: Arc<Mutex<u64>>,
}

impl Turns {
    /// The next turn, to be taken here or in the background.
    pub fn next(&mut self) -> Turns {
        self.asked += 1;
        self.clone()
    }

    /// Does this turn's work, unless a newer one was taken.
    pub fn take<T>(&self, does: impl FnOnce() -> T) -> Option<T> {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        (*done <= self.asked).then(|| {
            *done = self.asked;
            does()
        })
    }

    /// Does work that no turn may come into.
    pub fn alone(&self, does: impl FnOnce()) {
        let _done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        does();
    }
}

fn millis() -> u128 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |now| now.as_millis())
}

/// What a note caught and not yet named is kept under: a name of its own,
/// so a note still being filed and the next one caught never share one.
const CAUGHT: &str = "caught/note-";

pub fn caught_key() -> String {
    format!("{CAUGHT}{}", millis())
}

/// The newest note caught and never filed, but those named in `except`.
pub fn caught_draft(cache: &Path, except: &[String]) -> Option<Draft> {
    let found = free(cache).into_iter().map(|(_, d)| d.path);
    let found = found.filter(|path| path.starts_with(CAUGHT) && !except.contains(path));
    let newest = found.max_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)))?;
    read_draft(cache, &newest)
}

/// The drafts that go to the brain by themselves, one of each page.
pub fn unsent(cache: &Path) -> Vec<Draft> {
    let found = free(cache).into_iter().filter(|(_, d)| d.goes_by_itself);
    let pages: BTreeSet<String> = found.map(|(_, d)| d.path).collect();
    (pages.iter())
        .filter_map(|path| read_draft(cache, path))
        .collect()
}

/// A draft of a page that the brain no longer has, but those named in
/// `except`: no page read offers it any more.
pub fn gone_draft(cache: &Path, has: impl Fn(&str) -> bool, except: &[String]) -> Option<Draft> {
    let found = free(cache).into_iter().map(|(_, d)| d.path);
    let gone =
        found.filter(|path| !path.starts_with(CAUGHT) && !has(path) && !except.contains(path));
    read_draft(cache, &gone.min()?)
}

/// Keeps `draft` as another run of the app does that is still open, until
/// what this gives is dropped; and where.
#[cfg(test)]
pub fn kept_by_another(cache: &Path, draft: &Draft) -> (PathBuf, File) {
    let run = format!("another-{}", millis());
    let held = hold(cache, &run, File::lock).unwrap();
    let file = draft_file(cache, &draft.path, &run);
    write_draft(&file, draft).unwrap();
    (file, held)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_kept_and_read_back_by_its_page() {
        let dir = std::env::temp_dir().join(format!("brain-drafts-{}", std::process::id()));
        let d = Draft {
            path: "knowledge/a/b.md".into(),
            base: "old".into(),
            version: Some("v1".into()),
            text: "new".into(),
            goes_by_itself: false,
        };
        keep_draft(&dir, &d).unwrap();
        assert_eq!(read_draft(&dir, "knowledge/a/b.md"), Some(d));
        assert_eq!(read_draft(&dir, "knowledge/a/c.md"), None);
        drop_draft(&dir, "knowledge/a/b.md");
        assert_eq!(read_draft(&dir, "knowledge/a/b.md"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_a_run_that_ended_left_is_taken_over_one_by_one() {
        let dir = std::env::temp_dir().join(format!("ahjo-brain-runs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let of = |text: &str| Draft {
            path: "sea/tides.md".into(),
            base: String::new(),
            version: None,
            text: text.into(),
            goes_by_itself: true,
        };
        let texts = || -> Vec<String> { unsent(&dir).into_iter().map(|d| d.text).collect() };
        let (file, open) = kept_by_another(&dir, &of("theirs"));
        // One of an app before runs had names.
        write_draft(&dir.join("drafts/sea__tides.md.json"), &of("old")).unwrap();
        assert_eq!(texts(), ["old"]);
        drop(open);
        assert_eq!(texts(), ["old"], "its own first");
        assert!(file.exists());
        drop_draft(&dir, "sea/tides.md");
        assert_eq!(texts(), ["theirs"]);
        assert!(!file.exists());
        drop_draft(&dir, "sea/tides.md");
        assert_eq!(texts(), [""; 0]);
        let left = std::fs::read_dir(dir.join("drafts")).unwrap().count();
        assert_eq!(left, 1, "only the lock of this run");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_that_could_not_lock_counts_as_open() {
        let dir = std::env::temp_dir().join(format!("ahjo-brain-unlocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let none = |_: &File| Err(ErrorKind::Unsupported.into());
        assert!(hold(&dir, "another", none).is_err());
        let draft = Draft {
            path: "sea/tides.md".into(),
            base: String::new(),
            version: None,
            text: "theirs".into(),
            goes_by_itself: true,
        };
        write_draft(&draft_file(&dir, &draft.path, "another"), &draft).unwrap();
        assert_eq!(unsent(&dir), []);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_newest_note_caught_comes_back_but_one_being_filed() {
        let dir = std::env::temp_dir().join(format!("ahjo-brain-caught-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(caught_draft(&dir, &[]), None);
        let note = |path: &str| Draft {
            path: path.into(),
            base: String::new(),
            version: None,
            text: format!("# {path}"),
            goes_by_itself: false,
        };
        for p in ["caught/note-900", "caught/note-1000", "knowledge/a.md"] {
            keep_draft(&dir, &note(p)).unwrap();
        }
        assert_eq!(caught_draft(&dir, &[]), Some(note("caught/note-1000")));
        assert_eq!(
            caught_draft(&dir, &["caught/note-1000".into()]),
            Some(note("caught/note-900"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
