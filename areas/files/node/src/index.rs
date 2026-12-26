//! Every file under the roots, by path and time of change, read by one walk
//! when asked for and kept a little while: what changed most recently, and
//! files by part of their name, answer from it as fast as typing.
//!
//! A walk follows the rules of [`super::find`]: no hidden folders, no
//! generated ones and no other mounted filesystem. It never follows a link:
//! a find answers a link to a file under the roots, followed only once its
//! path holds the words asked for; what changed lists files alone. Nothing walks on its
//! own: a request builds the index (or refreshes a stale one), and the
//! index is let go once nobody has asked for it a while.
//!
//! A find also takes the folder its asker stands in. Its files come first,
//! and can be asked for alone: that answer never waits for a walk of the
//! roots. When the roots' walk left the folder out (it lies under a hidden
//! or generated one), it is walked for this find alone, so what is beside
//! you is always found.
//!
//! A walk reads folders on several threads: the roots hold hundreds of
//! thousands of files, and one thread took seconds over them.

use super::roots::Roots;
use ahjo_files_contract::{Changed, Match, Matches};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The most files one walk takes in.
const MOST: usize = 2_000_000;
/// The most files the walk of the folder a find stands in takes in.
const MOST_NEAR: usize = 100_000;
/// The most threads one walk reads folders on.
const WALKERS: usize = 8;
/// How many of a path's last parts a word spelled loosely runs through.
const LOOSE_DEPTH: usize = 3;
/// The fewest letters of a word a slip is looked for in.
const SLIP_LETTERS: usize = 4;
/// Results a name find answers.
const RESULTS: usize = 50;
/// What changed answers this many lines at most.
pub const RECENT: usize = 40;
/// How old an index a recent-changes answer accepts, and a name find (a
/// find answers from an older one and refreshes it behind; only one that
/// comes up empty waits for a walk begun since it was asked).
const FRESH: Duration = Duration::from_secs(2);
const USABLE: Duration = Duration::from_secs(60);
/// Unused this long, the index is let go.
const IDLE: Duration = Duration::from_secs(120);

#[derive(Debug)]
struct Item {
    path: String,
    /// Where the name starts in `path`.
    name: usize,
    modified: u64,
    /// A link, not yet followed: [`find_in`] answers it only when it leads
    /// to a file under the roots.
    link: bool,
}

struct Built {
    /// When its walk began: it holds every file written before that.
    began: Instant,
    at: Instant,
    items: Arc<Vec<Item>>,
}

#[derive(Default)]
pub struct Index {
    built: Mutex<Option<Built>>,
    /// Held while a walk runs, so two requests never walk at once.
    walking: Mutex<()>,
    used: Mutex<Option<Instant>>,
}

impl Index {
    /// What changed most recently, newest first, as [`super::recent`]
    /// sums it up.
    pub fn recent(self: &Arc<Self>, roots: &Roots, most: usize) -> Vec<Changed> {
        let items = self.items(roots, FRESH, false);
        recent_of(&items, roots, most)
    }

    /// Files whose path holds every word of `query`: those under `near`
    /// first, and those whose name holds the words before the rest. It
    /// looks under every root, and under `near` when the roots' walk leaves
    /// that folder out. It says that there is none only from a walk begun
    /// after it was asked, so a file just written is not missed. A file that
    /// is not `shown` to the asker is none to it.
    pub fn find(
        self: &Arc<Self>,
        roots: &Roots,
        query: &str,
        near: Option<&Path>,
        shown: impl Fn(&Path) -> bool,
    ) -> Matches {
        let Some(words) = words(query) else {
            return nothing();
        };
        let asked = Instant::now();
        let items = self.items(roots, USABLE, true);
        let beside = match near {
            Some(folder) if left_out(roots, folder) => walk_one(folder),
            _ => Vec::new(),
        };
        let among = |items: &[Item]| {
            find_in(
                beside.iter().chain(items.iter()),
                &words,
                near,
                linked(roots),
                &shown,
            )
        };
        let found = among(&items);
        if !found.matches.is_empty() {
            return found;
        }
        among(&self.walk(roots, |built| built.began >= asked))
    }

    /// The same find over the files under `folder` alone: what
    /// [`Self::find`] puts first, answered without a walk of the roots.
    /// Only names as written: a looser one here may give way to a file
    /// elsewhere, and a waiting Enter opens the first answered.
    pub fn find_beside(
        &self,
        roots: &Roots,
        query: &str,
        folder: &Path,
        shown: impl Fn(&Path) -> bool,
    ) -> Matches {
        let Some(words) = words(query) else {
            return nothing();
        };
        let kept = match self.built.lock().unwrap().as_ref() {
            Some(b) if b.at.elapsed() <= USABLE && !left_out(roots, folder) => {
                Some(b.items.clone())
            }
            _ => None,
        };
        let written = |i: &&Item| {
            let path = i.path.to_lowercase();
            words.iter().all(|w| path.contains(w.as_str()))
        };
        match kept {
            Some(items) => find_in(
                items
                    .iter()
                    .filter(|i| under(&i.path, folder))
                    .filter(written),
                &words,
                None,
                linked(roots),
                &shown,
            ),
            None => find_in(
                walk_one(folder).iter().filter(written),
                &words,
                None,
                linked(roots),
                &shown,
            ),
        }
    }

    /// The files changed most recently under `folder`, newest first, each
    /// as itself: what one line of [`Self::recent`] stands for.
    pub fn recent_under(
        self: &Arc<Self>,
        roots: &Roots,
        folder: &Path,
        most: usize,
    ) -> Vec<Changed> {
        let items = self.items(roots, FRESH, false);
        let inside = newest(&items, roots, |i| Path::new(&i.path).starts_with(folder));
        let paths: Vec<&str> = inside.iter().map(|i| i.path.as_str()).collect();
        let ignored = super::recent::ignored(&paths);
        inside
            .into_iter()
            .filter(|i| !ignored.contains(&i.path))
            .take(most)
            .map(|i| Changed {
                path: i.path.clone(),
                modified: i.modified,
                files: None,
            })
            .collect()
    }

    fn items(self: &Arc<Self>, roots: &Roots, age: Duration, behind: bool) -> Arc<Vec<Item>> {
        *self.used.lock().unwrap() = Some(Instant::now());
        let stale = {
            let built = self.built.lock().unwrap();
            match built.as_ref() {
                Some(b) if b.at.elapsed() <= FRESH.min(age) => return b.items.clone(),
                Some(b) if behind && b.at.elapsed() <= age => Some(b.items.clone()),
                _ => None,
            }
        };
        if let Some(items) = stale {
            // Answer now; the next question gets a fresh walk.
            let me = self.clone();
            let roots = roots.clone();
            std::thread::spawn(move || me.walk(&roots, |b| b.at.elapsed() <= FRESH));
            return items;
        }
        self.walk(roots, |b| b.at.elapsed() <= age.min(FRESH))
    }

    /// Walks unless the last walk `will_do`: requests that wait for one
    /// share it.
    fn walk(self: &Arc<Self>, roots: &Roots, will_do: impl Fn(&Built) -> bool) -> Arc<Vec<Item>> {
        let _one = self.walking.lock().unwrap();
        if let Some(b) = self.built.lock().unwrap().as_ref()
            && will_do(b)
        {
            return b.items.clone();
        }
        let began = Instant::now();
        let items = Arc::new(walk(roots));
        let first = self
            .built
            .lock()
            .unwrap()
            .replace(Built {
                began,
                at: Instant::now(),
                items: items.clone(),
            })
            .is_none();
        if first {
            let me = Arc::downgrade(self);
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(IDLE);
                    let Some(me) = me.upgrade() else { return };
                    let used = me.used.lock().unwrap().is_none_or(|u| u.elapsed() >= IDLE);
                    if used {
                        *me.built.lock().unwrap() = None;
                        return;
                    }
                }
            });
        }
        items
    }
}

fn walk(roots: &Roots) -> Vec<Item> {
    let starts = roots
        .list()
        .into_iter()
        .map(|r| PathBuf::from(r.path))
        .collect();
    walk_into(starts, MOST)
}

/// The files under the one folder a find stands in.
fn walk_one(folder: &Path) -> Vec<Item> {
    walk_into(vec![folder.to_path_buf()], MOST_NEAR)
}

/// What the threads of one walk share: the folders still to read and how
/// many threads are reading one now, and every folder entered so far (a
/// root inside another root is read once).
struct Walk {
    pending: Mutex<(Vec<PathBuf>, usize)>,
    more: Condvar,
    entered: Mutex<HashSet<PathBuf>>,
    found: AtomicUsize,
    most: usize,
    mounts: Vec<PathBuf>,
}

/// Every file under `starts`, until they are `most`. A start is always
/// entered; under it the walk's rules hold.
fn walk_into(starts: Vec<PathBuf>, most: usize) -> Vec<Item> {
    let walk = Walk {
        pending: Mutex::new((starts, 0)),
        more: Condvar::new(),
        entered: Mutex::new(HashSet::new()),
        found: AtomicUsize::new(0),
        most,
        mounts: super::find::mount_points(),
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(WALKERS));
    std::thread::scope(|scope| {
        let walkers: Vec<_> = (0..threads).map(|_| scope.spawn(|| walk.run())).collect();
        walkers
            .into_iter()
            .flat_map(|w| w.join().expect("a walk thread"))
            .collect()
    })
}

impl Walk {
    /// Reads folders until none is left and no thread may add one.
    fn run(&self) -> Vec<Item> {
        let mut items = Vec::new();
        while let Some(dir) = self.next() {
            let mut below = Vec::new();
            if self.entered.lock().unwrap().insert(dir.clone()) {
                self.read(&dir, &mut items, &mut below);
            }
            let mut pending = self.pending.lock().unwrap();
            pending.0.append(&mut below);
            pending.1 -= 1;
            self.more.notify_all();
        }
        items
    }

    /// A folder to read; none once all are read or the walk is full.
    fn next(&self) -> Option<PathBuf> {
        let mut pending = self.pending.lock().unwrap();
        loop {
            if self.found.load(Ordering::Relaxed) >= self.most {
                pending.0.clear();
            }
            if let Some(dir) = pending.0.pop() {
                pending.1 += 1;
                return Some(dir);
            }
            if pending.1 == 0 {
                return None;
            }
            pending = self.more.wait(pending).unwrap();
        }
    }

    fn read(&self, dir: &Path, items: &mut Vec<Item>, below: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                if !super::find::skipped(&name) && !self.mounts.contains(&path) {
                    below.push(path);
                }
            } else if (kind.is_file() || kind.is_symlink())
                && let Some(text) = path.to_str()
            {
                if self.found.fetch_add(1, Ordering::Relaxed) >= self.most {
                    return;
                }
                let modified = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_millis() as u64);
                items.push(Item {
                    name: text.len() - name.len(),
                    path: text.to_owned(),
                    modified,
                    link: kind.is_symlink(),
                });
            }
        }
    }
}

/// Whether the walk of the roots never enters `folder` (canonical, under a
/// root): a folder on the way down to it is skipped or is another mount.
fn left_out(roots: &Roots, folder: &Path) -> bool {
    let mounts = super::find::mount_points();
    let Some(root) = roots
        .list()
        .into_iter()
        .map(|r| PathBuf::from(r.path))
        .filter(|r| folder.starts_with(r))
        .max_by_key(|r| r.as_os_str().len())
    else {
        return false;
    };
    let Ok(below) = folder.strip_prefix(&root) else {
        return false;
    };
    let mut at = root;
    below.components().any(|part| {
        at.push(part);
        part.as_os_str().to_str().is_none_or(super::find::skipped) || mounts.contains(&at)
    })
}

fn recent_of(items: &[Item], roots: &Roots, most: usize) -> Vec<Changed> {
    use super::recent;
    let order = newest(items, roots, |_| true);
    let paths: Vec<&str> = order.iter().map(|i| i.path.as_str()).collect();
    let ignored = recent::ignored(&paths);
    let files: Vec<recent::File> = order
        .iter()
        .filter(|i| !ignored.contains(&i.path))
        .map(|i| recent::File {
            path: &i.path,
            modified: i.modified,
        })
        .collect();
    let roots: Vec<String> = roots.list().into_iter().map(|r| r.path).collect();
    recent::summarize(&files, &roots, most)
}

/// The newest of the items `asked` for that count as a change, newest
/// first: files of their own, not a link or a program's state, and none
/// withheld from the current call. Whether one is withheld takes the disk,
/// so it is asked of the newest only, until there are enough.
fn newest<'a>(items: &'a [Item], roots: &Roots, asked: impl Fn(&Item) -> bool) -> Vec<&'a Item> {
    let mut order: Vec<&Item> = (items.iter())
        .filter(|i| !i.link && !super::recent::machine_state(&i.path[i.name..]) && asked(i))
        .collect();
    order.sort_unstable_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
    (order.into_iter())
        .filter(|i| !roots.withheld_from_connectors(Path::new(&i.path)))
        .take(super::recent::CANDIDATES)
        .collect()
}

/// A find's words, lowered; none when it has none.
fn words(query: &str) -> Option<Vec<String>> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    (!words.is_empty()).then_some(words)
}

fn nothing() -> Matches {
    Matches {
        matches: vec![],
        truncated: false,
    }
}

/// Whether the file at `path` lies under `folder`.
fn under(path: &str, folder: &Path) -> bool {
    Path::new(path).starts_with(folder)
}

/// Whether the link at a path leads to a file under `roots`, as the tree
/// opens it.
fn linked(roots: &Roots) -> impl Fn(&str) -> bool {
    |link| super::find::linked_file(roots, Path::new(link)).is_some()
}

/// The best of `items` for `words`. A link among them is followed, by
/// `linked`, only once its path holds the words. What is not `shown` neither
/// takes a place among the results nor tells that there are more: it is
/// asked of the best in turn, not of every hit, as it looks at the disk.
fn find_in<'a>(
    items: impl Iterator<Item = &'a Item>,
    words: &[String],
    near: Option<&Path>,
    linked: impl Fn(&str) -> bool,
    shown: impl Fn(&Path) -> bool,
) -> Matches {
    // Rank: under the folder stood in, every word in the name, the name
    // starting with the first word, then the shorter path, the newer, and
    // the path itself (a walk lists files in no fixed order).
    let mut hits = Vec::new();
    for item in items {
        let path = item.path.to_lowercase();
        // Found anew: lowering can change how many bytes a letter takes.
        let name = &path[path.rfind('/').map_or(0, |i| i + 1)..];
        // A word not in the path may still be its letters in order through
        // the file's last folders ("cartmod" for cart/model.rs); those
        // files come after every file that holds the words as written. The
        // names one slip of the hand away ("gudie") are for when none does.
        let written = |w: &String| path.contains(w.as_str());
        let loose = if words.iter().all(written) {
            0
        } else if words.iter().all(|w| written(w) || spelled_in(&path, w)) {
            1
        } else if words
            .iter()
            .all(|w| written(w) || spelled_in(&path, w) || slipped_in(name, w))
        {
            2
        } else {
            continue;
        };
        if item.link && !linked(&item.path) {
            continue;
        }
        let rank = if name.starts_with(words[0].as_str()) {
            0
        } else if words.iter().all(|w| name.contains(w.as_str())) {
            1
        } else if words.iter().any(|w| name.contains(w.as_str())) {
            2
        } else {
            3
        };
        let away = !near.is_some_and(|folder| under(&item.path, folder));
        let key = (
            loose,
            away,
            rank,
            item.path.len(),
            u64::MAX - item.modified,
            item.path.as_str(),
        );
        hits.push((key, item));
    }
    hits.sort_unstable_by_key(|hit| hit.0);
    let mut best: Vec<(u8, &Item)> = Vec::new();
    for (key, item) in hits {
        // The names a slip away come last, for when none is as written.
        if best.len() > RESULTS || (key.0 == 2 && best.first().is_some_and(|b| b.0 == 0)) {
            break;
        }
        if shown(Path::new(&item.path)) {
            best.push((key.0, item));
        }
    }
    let truncated = best.len() > RESULTS;
    best.truncate(RESULTS);
    Matches {
        matches: best
            .into_iter()
            .map(|(_, item)| Match {
                path: item.path.clone(),
                name: item.path[item.name..].to_owned(),
                line: None,
                text: None,
            })
            .collect(),
        truncated,
    }
}

/// Whether `word`, letters and digits only, appears in order through the
/// last [`LOOSE_DEPTH`] parts of `path`, its first letter at the start of
/// a part or of a word in one, so it runs through a folder and a name
/// rather than across the roots.
fn spelled_in(path: &str, word: &str) -> bool {
    let start = path
        .rmatch_indices('/')
        .nth(LOOSE_DEPTH - 1)
        .map_or(0, |(i, _)| i + 1);
    let tail = &path[start..];
    // A word with a dot or a dash in it is a name as written.
    if !word.chars().all(char::is_alphanumeric) {
        return false;
    }
    let mut letters = word.chars();
    let Some(first) = letters.next() else {
        return false;
    };
    let mut prev = '/';
    let Some(at) = tail.char_indices().find_map(|(i, c)| {
        let found = c == first && !prev.is_alphanumeric();
        prev = c;
        found.then(|| i + c.len_utf8())
    }) else {
        return false;
    };
    let mut rest = tail[at..].chars();
    letters.all(|l| rest.any(|c| c == l))
}

/// Whether a word in `name` begins as `word` with one slip: a letter
/// wrong, missing or extra, or two swapped. The word must be
/// [`SLIP_LETTERS`] long, and longer for an extra one, or nearly any name
/// would do.
fn slipped_in(name: &str, word: &str) -> bool {
    if word.chars().nth(SLIP_LETTERS - 1).is_none() {
        return false;
    }
    let mut prev = '/';
    name.char_indices().any(|(i, c)| {
        let starts = c.is_alphanumeric() && !prev.is_alphanumeric();
        prev = c;
        starts && begins_with_slip(&name[i..], word)
    })
}

/// Whether `text` begins as `word` does but for one slip.
fn begins_with_slip(text: &str, word: &str) -> bool {
    let long = word.chars().nth(SLIP_LETTERS).is_some();
    let (mut t, mut w) = (text.chars(), word.chars());
    loop {
        let (text, word) = (t.clone(), w.clone());
        let (a, b) = (t.next(), w.next());
        let Some(b) = b else {
            return true;
        };
        if a == Some(b) {
            continue;
        }
        let begins =
            |text: std::str::Chars, word: std::str::Chars| text.as_str().starts_with(word.as_str());
        let swapped = || {
            let (mut t, mut w) = (t.clone(), w.clone());
            t.next() == Some(b) && w.next() == a && begins(t, w)
        };
        return begins(t.clone(), w.clone())
            || (long && begins(text, w.clone()))
            || begins(t.clone(), word)
            || swapped();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    fn item(path: &str, modified: u64) -> Item {
        Item {
            name: path.rfind('/').map_or(0, |i| i + 1),
            path: path.into(),
            modified,
            link: false,
        }
    }

    #[test]
    fn find_takes_every_word_and_ranks_names_first() {
        let items = [
            item("/r/terrain/notes.md", 1),
            item("/r/src/world/terrain_generator.rs", 1),
            item("/r/src/terrain.rs", 1),
            item("/r/docs/generator.md", 1),
        ];
        let found = |q: &str| -> Vec<String> {
            let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
            find_in(items.iter(), &words, None, |_| false, |_| true)
                .matches
                .into_iter()
                .map(|m| m.path)
                .collect()
        };
        assert_eq!(
            found("terrain"),
            [
                "/r/src/terrain.rs",
                "/r/src/world/terrain_generator.rs",
                "/r/terrain/notes.md"
            ]
        );
        assert_eq!(found("Gen world"), ["/r/src/world/terrain_generator.rs"]);
        assert!(found("nothing").is_empty());
    }

    #[test]
    fn letters_in_order_through_a_folder_and_a_name_find_a_file_after_whole_words() {
        let items = [
            item("/r/src/cart/model.rs", 1),
            item("/r/src/checkout/model.rs", 1),
            item("/r/src/cartmodel_notes.md", 1),
            item("/r/docs/cart.md", 1),
            item("/root/deep/a/b/c/model.rs", 1),
        ];
        let found = |q: &str| -> Vec<String> {
            let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
            find_in(items.iter(), &words, None, |_| false, |_| true)
                .matches
                .into_iter()
                .map(|m| m.path)
                .collect()
        };
        assert_eq!(
            found("cartmod"),
            ["/r/src/cartmodel_notes.md", "/r/src/cart/model.rs"]
        );
        assert_eq!(found("chkmodel"), ["/r/src/checkout/model.rs"]);
        // Letters must begin a part, and stay within the last few.
        assert!(found("artmod").iter().all(|p| p.contains("cartmodel")));
        assert!(found("rootmodel").is_empty());
    }

    #[test]
    fn a_name_one_slip_away_is_found_when_none_is_as_written() {
        let items = [
            item("/r/docs/guide.md", 1),
            item("/r/docs/my_guide.md", 1),
            item("/r/docs/glide.md", 1),
            item("/r/guide/other.md", 1),
        ];
        let found = |q: &str| -> Vec<String> {
            find_in(items.iter(), &[q.to_string()], None, |_| false, |_| true)
                .matches
                .into_iter()
                .map(|m| m.path)
                .collect()
        };
        let guides = ["/r/docs/guide.md", "/r/docs/my_guide.md"];
        // Two swapped, one wrong, one extra, one missing.
        for slip in ["gudie", "guode", "huide", "guiide", "guide.d"] {
            assert_eq!(found(slip), guides, "{slip}");
        }
        assert_eq!(found("glidemd").len(), 1, "letters in order, as before");
        // Typed right, it brings no names that are only like it.
        assert_eq!(found("glide"), ["/r/docs/glide.md"]);
        // Too short to tell, or two slips.
        for no in ["hui", "gduei"] {
            assert!(!found(no).iter().any(|p| p == guides[0]), "{no}");
        }
    }

    #[test]
    fn beside_you_only_names_as_written_are_offered() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        for file in ["here/realm.txt", "here/r-e-a-d.txt", "there/read.md"] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x").unwrap();
        }
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let (index, here) = (Arc::new(Index::default()), root.join("here"));
        let beside = |index: &Index, query: &str| {
            let found = index.find_beside(&roots, query, &here, |_| true).matches;
            found.into_iter().map(|m| m.name).collect::<Vec<_>>()
        };
        // Before the index is kept, and from it.
        assert!(beside(&index, "read").is_empty());
        let all = index.find(&roots, "read", Some(&here), |_| true).matches;
        assert_eq!(all[0].name, "read.md");
        assert!(beside(&index, "read").is_empty());
        assert_eq!(beside(&index, "realm"), ["realm.txt"]);
    }

    #[test]
    fn a_file_written_after_the_walk_is_found_by_the_first_find_nothing_else_answers() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        std::fs::write(root.join("guide.md"), "x").unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let index = Arc::new(Index::default());
        let found = |query: &str| {
            let found = index.find(&roots, query, None, |_| true).matches;
            found.into_iter().map(|m| m.name).collect::<Vec<_>>()
        };
        let walked = || index.built.lock().unwrap().as_ref().unwrap().began;
        assert_eq!(found("guide"), ["guide.md"]);
        let first = walked();
        std::fs::write(root.join("plan.txt"), "x").unwrap();
        assert_eq!(found("plan"), ["plan.txt"]);
        assert!(walked() > first);
    }

    /// To a chat a withheld file is not there: a find that has only such
    /// looks again as an empty one does (ahjo-eeg4, from its review).
    #[test]
    fn a_find_of_only_what_is_not_shown_looks_again() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        std::fs::write(root.join("plan-withheld.md"), "x").unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let index = Arc::new(Index::default());
        let found = || {
            let found = index.find(&roots, "plan", None, |p| !p.ends_with("plan-withheld.md"));
            let names = found.matches.into_iter().map(|m| m.name);
            names.collect::<Vec<_>>()
        };
        assert!(found().is_empty());
        std::fs::write(root.join("plan.txt"), "x").unwrap();
        assert_eq!(found(), ["plan.txt"]);
    }

    /// Sixty withheld files fill no place of the fifty, and are not told of
    /// (ahjo-eeg4, from its second review).
    #[test]
    fn what_is_not_shown_takes_no_place_and_is_not_told_of() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        for n in 0..RESULTS + 10 {
            std::fs::write(root.join(format!("plan-w{n:02}")), "x").unwrap();
        }
        std::fs::create_dir(root.join("zz")).unwrap();
        std::fs::write(root.join("zz/my-plan-shown.txt"), "x").unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let index = Arc::new(Index::default());
        let shown = |p: &Path| p.ends_with("zz/my-plan-shown.txt");
        for found in [
            index.find(&roots, "plan", None, shown),
            index.find_beside(&roots, "plan", &root, shown),
        ] {
            let names: Vec<_> = found.matches.into_iter().map(|m| m.name).collect();
            assert_eq!(names, ["my-plan-shown.txt"]);
            assert!(!found.truncated);
        }
        assert!(index.find(&roots, "plan", None, |_| true).truncated);
    }

    /// Lowered, this capital is a byte shorter than as written.
    #[test]
    fn a_path_that_shrinks_when_lowered_is_searched() {
        let items = [item("/r/\u{1e9e}/\u{e4}.md", 1)];
        let found = |q: &str| {
            find_in(items.iter(), &[q.to_string()], None, |_| false, |_| true)
                .matches
                .len()
        };
        assert_eq!((found("nothing"), found("\u{e4}.md")), (0, 1));
    }

    #[test]
    fn what_is_under_the_folder_stood_in_comes_first() {
        let items = [
            item("/r/terrain.rs", 1),
            item("/r/here/deep/old_terrain.rs", 1),
            item("/r/here/terrain_notes.md", 1),
            item("/r/hereafter/terrain.rs", 1),
        ];
        let words = ["terrain".to_string()];
        let paths = |near: Option<&Path>| -> Vec<String> {
            find_in(items.iter(), &words, near, |_| false, |_| true)
                .matches
                .into_iter()
                .map(|m| m.path)
                .collect()
        };
        assert_eq!(paths(None)[0], "/r/terrain.rs");
        assert_eq!(
            paths(Some(Path::new("/r/here"))),
            [
                "/r/here/terrain_notes.md",
                "/r/here/deep/old_terrain.rs",
                "/r/terrain.rs",
                "/r/hereafter/terrain.rs"
            ],
            "its own files, best first, then the rest; a folder named alike is not it"
        );
    }

    #[test]
    fn a_walk_skips_hidden_and_generated_folders_and_counts_a_file_once() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("src/a.rs"), "a").unwrap();
        fs::write(root.join(".git/HEAD"), "x").unwrap();
        fs::write(root.join("target/b.rs"), "b").unwrap();
        let roots = Roots::new(&[root.clone(), root.join("src")], None).unwrap();
        let index = Arc::new(Index::default());
        let recent = index.recent(&roots, RECENT);
        assert_eq!(recent.len(), 1);
        assert!(recent[0].path.ends_with("/src/a.rs"));
        let found = index.find(&roots, "a.rs", None, |_| true);
        assert_eq!(found.matches.len(), 1);
        assert_eq!(found.matches[0].name, "a.rs");
    }

    #[cfg(unix)]
    #[test]
    fn a_find_answers_a_link_to_a_file_under_the_roots_and_no_other_link() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        fs::create_dir_all(root.join("dir")).unwrap();
        fs::write(root.join("55-target.txt"), "linked").unwrap();
        std::os::unix::fs::symlink("55-target.txt", root.join("55-link.txt")).unwrap();
        let outside = scratch.file("outside.txt", "outside");
        std::os::unix::fs::symlink(&outside, root.join("55-away.txt")).unwrap();
        std::os::unix::fs::symlink("dir", root.join("55-dir")).unwrap();
        std::os::unix::fs::symlink(".", root.join("55-loop")).unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let index = Arc::new(Index::default());
        let names = |found: Matches| -> Vec<String> {
            let mut names: Vec<_> = found.matches.into_iter().map(|m| m.name).collect();
            names.sort();
            names
        };
        assert_eq!(
            names(index.find(&roots, "55-", None, |_| true)),
            ["55-link.txt", "55-target.txt"]
        );
        assert_eq!(
            names(index.find(&roots, "55-link.txt", None, |_| true)),
            ["55-link.txt"]
        );
        assert_eq!(
            names(index.find_beside(&roots, "55-link", &root, |_| true)),
            ["55-link.txt"]
        );
        // What changed is the file itself, not a link to it.
        let recent = index.recent(&roots, RECENT);
        assert_eq!(recent.len(), 1);
        assert!(recent[0].path.ends_with("/55-target.txt"));
    }

    #[test]
    fn a_find_covers_the_folder_it_stands_in_under_a_hidden_one() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let here = root.join(".cache/walk/work");
        fs::create_dir_all(here.join("deep")).unwrap();
        fs::create_dir_all(root.join(".cache/other")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(here.join("pic.png"), "p").unwrap();
        fs::write(here.join("deep/pic-two.png"), "p").unwrap();
        fs::write(root.join(".cache/other/pic.png"), "p").unwrap();
        fs::write(root.join("src/pic.rs"), "p").unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let index = Arc::new(Index::default());
        let names = |near: Option<&Path>, q: &str| -> Vec<String> {
            let root = root.to_str().unwrap();
            index
                .find(&roots, q, near, |_| true)
                .matches
                .into_iter()
                .map(|m| m.path[root.len()..].replace('\\', "/"))
                .collect()
        };
        // From nowhere the hidden folder stays out of the broad walk.
        assert_eq!(names(None, "pic"), ["/src/pic.rs"]);
        // Standing in it, its files are found, by name or by words of the
        // path; its hidden neighbour still is not.
        assert_eq!(
            names(Some(&here), "pic"),
            [
                "/.cache/walk/work/pic.png",
                "/.cache/walk/work/deep/pic-two.png",
                "/src/pic.rs"
            ]
        );
        // Asked for alone, what is beside you is the head of that answer,
        // whether the roots' walk covers the folder or not.
        let beside = |folder: &Path| -> Vec<String> {
            index
                .find_beside(&roots, "pic", folder, |_| true)
                .matches
                .into_iter()
                .map(|m| m.name)
                .collect()
        };
        assert_eq!(beside(&here), ["pic.png", "pic-two.png"]);
        assert_eq!(beside(&root.join("src")), ["pic.rs"]);
        assert_eq!(
            Index::default()
                .find_beside(&roots, "pic", &root.join("src"), |_| true)
                .matches
                .len(),
            1,
            "with no index kept, the folder is walked"
        );
        assert_eq!(
            names(Some(&here), "walk pic.png"),
            ["/.cache/walk/work/pic.png"]
        );
        // A folder the broad walk covers is not walked twice.
        assert_eq!(names(Some(&root.join("src")), "pic"), ["/src/pic.rs"]);
    }

    #[test]
    fn what_changed_under_a_folder_lists_its_files_newest_first() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::create_dir_all(root.join("c")).unwrap();
        for (path, at) in [("a/one.md", 10), ("a/b/two.md", 30), ("c/three.md", 20)] {
            let file = fs::File::create(root.join(path)).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(at))
                .unwrap();
        }
        fs::write(root.join("a/x.lock"), "x").unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let index = Arc::new(Index::default());
        let under = index.recent_under(&roots, &root.join("a"), RECENT);
        let names: Vec<&str> = under
            .iter()
            .map(|c| c.path.rsplit(['/', '\\']).next().unwrap())
            .collect();
        assert_eq!(names, ["two.md", "one.md"]);
    }
}
