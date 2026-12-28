//! Finding pages by what the words asked mean. A thread keeps a vector of every
//! part of every page that holds, in a file of its own, so the words can be
//! indexed again without working the vectors out again: that takes a model
//! milliseconds for each part, some minutes for 3,000 pages and hours for a
//! hundred times as many. Whoever asks meanwhile is told how far it is.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};
use std::thread;
use std::time::Duration;

use regex::Regex;

use crate::folder::Moment;
use crate::front::split;
use crate::memory::{self, Busy};
use crate::model::{Embed, Vector};
use crate::page::{Page, Piece, pieces};
use crate::pages::{self, Files, Read};
use crate::vectors::{Key, Vectors, key};

pub const FILE: &str = "meaning.vectors";
/// How much of a page's beginning is read for its meaning.
const LETTERS: usize = 1000;
/// How long a piece of a page is at most. With the names it begins with it is
/// within what the model reads (`MOST_TOKENS`) in most text, so that what a
/// long page says at its end is found too (ahjo-lbaq).
const PIECE: usize = 1200;
/// How much of its title and of its heading a piece begins with.
const TITLE: usize = 150;
const HEADING: usize = 200;
/// How much of a page's other names each part begins with.
const NAMES: usize = 350;
/// How soon a page that did not read is tried again.
const AGAIN: Duration = Duration::from_secs(1);
/// Words of a question: of one with a question mark, and of one without.
const MARKED_WORDS: usize = 4;
const QUESTION_WORDS: usize = 6;
const QUESTION_LETTERS: usize = 500;

/// Why a search did not go by meaning, or not by that of every page.
#[derive(Clone, Debug, PartialEq)]
pub enum NotReady {
    /// So many pages have their vectors.
    Building {
        done: usize,
        of: usize,
    },
    Failed(String),
}

impl NotReady {
    /// It in a sentence.
    pub fn told(&self) -> String {
        match self {
            NotReady::Building { of: 0, .. } => {
                "Searching by meaning is starting, so this went by the words alone.".into()
            }
            NotReady::Building { done, of } if is_early(*done, *of) => format!(
                "Searching by meaning has read {done} of {of} pages, so this went by the words \
                 alone."
            ),
            NotReady::Building { done, of } => format!(
                "Searching by meaning has read {done} of {of} pages, so more may be found later."
            ),
            NotReady::Failed(why) => {
                format!(
                    "Searching by meaning does not work, so this went by the words alone: {why}."
                )
            }
        }
    }
}

/// Whether so few pages have their vectors that being among them would say
/// more than being near.
fn is_early(done: usize, of: usize) -> bool {
    done * 10 < of * 9
}

/// A page near to what is asked, by its path.
#[derive(Clone, Debug, PartialEq)]
pub struct Near {
    pub path: String,
    /// The piece of its body, from 0, that is nearest; none for the page's
    /// beginning.
    pub piece: Option<usize>,
}

pub type Open = dyn Fn() -> Result<Box<dyn Embed>, String> + Send;

enum Told {
    Now(Arc<Moment>),
    Stop,
}

/// What the thread and the searches share.
#[derive(Default)]
struct Shared {
    /// None until it is open.
    vectors: RwLock<Option<Held>>,
    model: Mutex<Option<Box<dyn Embed>>>,
    /// How many questions wait for the model: they go before the pages.
    asking: AtomicUsize,
    /// What keeps it from answering, or from answering of every page.
    state: Mutex<Option<NotReady>>,
}

struct Held {
    vectors: Vectors,
    /// Every page that is or will be held.
    pages: HashMap<Key, Arc<Page>>,
}

pub struct Meaning {
    shared: Arc<Shared>,
    tell: Sender<Told>,
    is_stopped: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Meaning {
    /// Keeps the vectors of the pages in `root` in the folder `index`, made
    /// by the model that `open` gives.
    pub fn start(root: &Path, index: &Path, open: Box<Open>) -> Meaning {
        let shared = Arc::new(Shared::default());
        *lock(&shared.state) = Some(NotReady::Building { done: 0, of: 0 });
        let (tell, told) = mpsc::channel();
        let is_stopped = Arc::new(AtomicBool::new(false));
        let keeper = Keeper {
            root: root.to_owned(),
            file: index.join(FILE),
            open,
            shared: shared.clone(),
            is_stopped: is_stopped.clone(),
            followed: Files::default(),
            waiting: HashSet::new(),
            order: Vec::new(),
            fault: None,
        };
        Meaning {
            shared,
            tell,
            is_stopped,
            thread: Some(thread::spawn(move || keeper.run(&told))),
        }
    }

    /// What tells it how the pages are now.
    pub fn teller(&self) -> impl Fn(&Arc<Moment>) + Send + use<> {
        let tell = self.tell.clone();
        move |now| drop(tell.send(Told::Now(now.clone())))
    }

    /// Why it cannot answer, when something is wrong.
    pub fn fault(&self) -> Option<String> {
        match &*lock(&self.shared.state) {
            Some(NotReady::Failed(why)) => Some(why.clone()),
            _ => None,
        }
    }

    /// Up to `most` pages of those that `is_asked`, the nearest to `question`
    /// first, and why there may be others.
    pub fn nearest(
        &self,
        question: &str,
        most: usize,
        is_asked: impl Fn(&Page) -> bool,
    ) -> (Vec<Near>, Option<NotReady>) {
        let shared = &*self.shared;
        let state = || lock(&shared.state).clone();
        let is_by_word = |why: &Option<NotReady>| match why {
            Some(NotReady::Building { done, of }) => is_early(*done, *of),
            Some(NotReady::Failed(_)) => true,
            None => false,
        };
        let why = state();
        if is_by_word(&why) {
            return (Vec::new(), why);
        }
        shared.asking.fetch_add(1, Ordering::SeqCst);
        let asked = (lock(&shared.model).as_mut()).map(|model| model.embed_question(question));
        shared.asking.fetch_sub(1, Ordering::SeqCst);
        let asked = match asked {
            Some(Ok(asked)) => asked,
            Some(Err(why)) => return (Vec::new(), Some(NotReady::Failed(why))),
            None => return (Vec::new(), state()),
        };
        let held = shared
            .vectors
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(held) = &*held else {
            return (Vec::new(), state());
        };
        let is_asked = |page: Key| held.pages.get(&page).is_some_and(|page| is_asked(page));
        match held.vectors.nearest(&asked, most, is_asked) {
            Ok(near) => {
                // As it is now, so that what it says is true of the answer.
                let why = state();
                if is_by_word(&why) {
                    return (Vec::new(), why);
                }
                let near = (near.into_iter())
                    .map(|(page, part)| Near {
                        path: held.pages[&page].path.clone(),
                        piece: (part as usize).checked_sub(1),
                    })
                    .collect();
                (near, why)
            }
            Err(error) => {
                let why = format!("its vectors do not read: {error}");
                (Vec::new(), Some(NotReady::Failed(why)))
            }
        }
    }
}

impl Drop for Meaning {
    fn drop(&mut self) {
        self.is_stopped.store(true, Ordering::Relaxed);
        let _ = self.tell.send(Told::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Whether `asked` is worth looking for by meaning where no page matches its
/// words closely. One word alone is a name, or says too little.
pub fn is_phrase(asked: &str) -> bool {
    asked.split_whitespace().nth(1).is_some() && asked.chars().count() <= QUESTION_LETTERS
}

/// Whether `asked` is a question in words, whose meaning says more than they.
pub fn is_question(asked: &str) -> bool {
    static OPENING: LazyLock<Regex> = LazyLock::new(|| {
        let words = "who|what|when|where|why|which|how|can|could|did|do|does|would|should|is|was\
                     |are|have|has|will|tell me|explain";
        Regex::new(&format!(r"(?i)^(?:{words})\b")).unwrap()
    });
    let asked = asked.trim();
    let words = asked
        .split(|one: char| !one.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .count();
    let is_put = match asked.ends_with('?') {
        true => words >= MARKED_WORDS,
        false => words >= QUESTION_WORDS && OPENING.is_match(asked),
    };
    is_put && asked.chars().count() <= QUESTION_LETTERS
}

/// The one thread that writes the vectors.
struct Keeper {
    root: PathBuf,
    file: PathBuf,
    open: Box<Open>,
    shared: Arc<Shared>,
    is_stopped: Arc<AtomicBool>,
    /// The files that the vectors are of, but for those `waiting`.
    followed: Files,
    /// Pages of those whose vectors are to be made, or looked at. In a large
    /// brain all wait for long, or for good when there is no model, so no
    /// more than this is kept of each.
    waiting: HashSet<Key>,
    /// The same, the last changed last.
    order: Vec<Key>,
    fault: Option<String>,
}

impl Keeper {
    fn run(mut self, told: &Receiver<Told>) {
        loop {
            // Between two pages it only looks whether there is news.
            let is_idle = self.order.is_empty() || self.fault.is_some();
            let next = match (is_idle, self.waiting.is_empty() || self.fault.is_some()) {
                (false, _) => told
                    .try_recv()
                    .map_err(|error| error == TryRecvError::Empty),
                (true, true) => told.recv().map_err(|_| false),
                (true, false) => {
                    (told.recv_timeout(AGAIN)).map_err(|error| error == RecvTimeoutError::Timeout)
                }
            };
            let mut now = match next {
                Ok(Told::Now(now)) => Some(now),
                Ok(Told::Stop) | Err(false) => return,
                Err(true) => None,
            };
            while let Ok(newer) = told.try_recv() {
                match newer {
                    Told::Now(newer) => now = Some(newer),
                    Told::Stop => return,
                }
            }
            let _busy = Busy;
            let done = match &now {
                Some(now) => self.follow(now),
                None => self.one(),
            };
            self.fault = done.err();
            if let Some(why) = &self.fault
                && self.told(Some(NotReady::Failed(why.clone())))
            {
                eprintln!("ahjo: the brain does not search by meaning: {why}");
            }
            if self.fault.is_none() {
                let of = self.followed_many();
                let left = self.waiting.len();
                let building = NotReady::Building {
                    done: of.saturating_sub(left),
                    of,
                };
                self.told((left > 0).then_some(building));
            }
        }
    }

    /// Says how it is. Whether that is news.
    fn told(&self, state: Option<NotReady>) -> bool {
        let mut is = lock(&self.shared.state);
        let is_news = *is != state;
        *is = state;
        is_news
    }

    fn followed_many(&self) -> usize {
        let held = self.held();
        held.as_ref().map_or(0, |held| held.pages.len())
    }

    fn held(&self) -> std::sync::RwLockReadGuard<'_, Option<Held>> {
        (self.shared.vectors.read()).unwrap_or_else(PoisonError::into_inner)
    }

    fn write<T>(&self, run: impl FnOnce(&mut Held) -> std::io::Result<T>) -> Result<T, String> {
        let mut held = (self.shared.vectors.write()).unwrap_or_else(PoisonError::into_inner);
        let held = held.as_mut().ok_or("its vectors are not open")?;
        run(held).map_err(|error| format!("{}: {error}", self.file.display()))
    }

    /// Takes in what changed, and leaves the vectors of it to be made.
    fn follow(&mut self, now: &Moment) -> Result<(), String> {
        // First, as opening it takes memory that the vectors then can have.
        let model = self.model();
        if self.held().is_none() || !self.file.exists() {
            *(self.shared.vectors.write()).unwrap_or_else(PoisonError::into_inner) = None;
            self.followed = Files::default();
            self.waiting.clear();
            self.order.clear();
            // What reading the pages left would come on top of them.
            memory::hand_back();
            let vectors = Vectors::open(&self.file)
                .map_err(|error| format!("{}: {error}", self.file.display()))?;
            let mut held = (self.shared.vectors.write()).unwrap_or_else(PoisonError::into_inner);
            *held = Some(Held {
                vectors,
                pages: HashMap::new(),
            });
        }
        let (mut later, mut changed) = (Vec::new(), HashSet::new());
        let is_first = self
            .held()
            .as_ref()
            .is_some_and(|held| held.pages.is_empty());
        let changes = self.followed.changes(&now.files);
        self.write(|held| {
            for change in changes {
                let path = change.path();
                let page = key(path);
                changed.insert(page);
                let new = (change.new).filter(|new| !new.page.is_archived && new.page.is_read());
                let Some(new) = new else {
                    held.pages.remove(&page);
                    held.vectors.forget(page)?;
                    continue;
                };
                held.pages.insert(page, new.page.clone());
                if !held.vectors.is_held(page, stamp(new)) {
                    later.push((new.modified(), page));
                }
            }
            if is_first {
                // Gone while nothing followed the files.
                let gone: Vec<Key> = (held.vectors.pages())
                    .filter(|page| !held.pages.contains_key(page))
                    .collect();
                for page in gone {
                    held.vectors.forget(page)?;
                }
            }
            Ok(())
        })?;
        // Taken out of both: without a model nothing else empties `order`.
        if !changed.is_empty() {
            self.waiting.retain(|page| !changed.contains(page));
            self.order.retain(|page| !changed.contains(page));
        }
        self.followed = now.files.clone();
        // What was changed last is asked for first.
        later.sort_by_key(|(modified, _)| *modified);
        for (_, page) in later {
            self.order.push(page);
            self.waiting.insert(page);
        }
        model
    }

    fn model(&self) -> Result<(), String> {
        if lock(&self.shared.model).is_none() {
            // Opened first, so that no question waits for it.
            let model = (self.open)()?;
            *lock(&self.shared.model) = Some(model);
        }
        Ok(())
    }

    /// Makes the vectors of one page.
    fn one(&mut self) -> Result<(), String> {
        self.model()?;
        if self.order.is_empty() {
            self.order.extend(&self.waiting);
        }
        let Some(id) = self.order.pop().filter(|id| self.waiting.contains(id)) else {
            return Ok(());
        };
        let page = (self.held().as_ref()).and_then(|held| held.pages.get(&id).cloned());
        let Some(read) = page.and_then(|page| self.followed.read(&page.path)) else {
            return Ok(());
        };
        let (page, stamp) = (read.page.clone(), stamp(read));
        let Ok((_, bytes)) = pages::read(&self.root.join(&page.path)) else {
            // Deleted, which is told next, or tried again.
            return Ok(());
        };
        let text = String::from_utf8_lossy(&bytes);
        let parts: Vec<(Key, String)> = (parts(&page, split(&text).body).into_iter())
            .map(|text| (key(&text), text))
            .collect();
        let mut known: HashMap<Key, Vector> = self.write(|held| held.vectors.of(id))?;
        for (text, words) in &parts {
            if known.contains_key(text) {
                continue;
            }
            while self.shared.asking.load(Ordering::SeqCst) > 0 {
                thread::yield_now();
            }
            if self.is_stopped.load(Ordering::Relaxed) {
                return Ok(());
            }
            let made = (lock(&self.shared.model).as_mut()).map(|model| model.embed(words));
            known.insert(*text, made.ok_or("the model is not open")??);
        }
        let parts: Vec<(Key, Vector)> =
            (parts.iter().map(|(text, _)| (*text, known[text]))).collect();
        self.write(|held| held.vectors.put(id, stamp, &parts))?;
        self.waiting.remove(&id);
        Ok(())
    }
}

/// What stands for a page's file as it was read; zero when a later write may
/// not show.
fn stamp(read: &Read) -> Key {
    read.stamp().map_or(0, |stamp| key(&stamp.to_text()))
}

/// The texts of a page that get a vector each: its beginning after all it
/// says it is, then every piece of it after its title and heading alone, so
/// that a long summary does not drown what the piece says. A page that its
/// beginning holds whole has no pieces: they would only stand before pages
/// whose summary says what is asked.
fn parts(page: &Page, body: &str) -> Vec<String> {
    let names = page.aliases.join(", ");
    let beginning = [
        &page.title,
        &page.summary,
        cut(&names, NAMES),
        cut(body, LETTERS),
    ];
    let rest = match cut(body, LETTERS).len() < body.trim_end().len() {
        true => pieces(body, PIECE),
        false => Vec::new(),
    };
    let title = cut(&page.title, TITLE);
    let of_piece = |piece: Piece| {
        // What a nested heading is about is often said by its section's.
        let section = (piece.section).filter(|section| *section != piece.heading);
        let section = cut(section.unwrap_or_default(), HEADING);
        lines(&[title, section, cut(piece.heading, HEADING), piece.text])
    };
    std::iter::once(lines(&beginning))
        .chain(rest.into_iter().map(of_piece))
        .collect()
}

/// Piece `at` of `body`, as [`Near`] counts them.
pub fn piece(body: &str, at: usize) -> Option<Piece<'_>> {
    pieces(body, PIECE).into_iter().nth(at)
}

/// Each on a line, but for the empty.
fn lines(all: &[&str]) -> String {
    let all: Vec<&str> = (all.iter().copied())
        .filter(|one| !one.is_empty())
        .collect();
    all.join("\n")
}

/// The first `most` letters.
fn cut(text: &str, most: usize) -> &str {
    let end = text.char_indices().nth(most);
    &text[..end.map_or(text.len(), |(at, _)| at)]
}

fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many pages count for a place in two lists: the further down, the less.
const PLACE: f64 = 10.0;
/// What a place among the nearest counts, where one by word counts the rest.
/// Chosen on sets of questions (ahjo-ssz1.5.8), not by feel.
const SHARE: f64 = 0.35;
/// The same where no page matches the words closely.
const SHARE_OF_WEAK: f64 = 0.5;

/// Joins the pages found by word, the best first, with the nearest: each is
/// where its places in the two put it. A page that one of them lacks counts
/// as just after its last, so that a short list says little against it.
/// `is_weak` when the best by word may not be about what is asked.
pub fn join(by_word: &[i64], near: &[i64], is_weak: bool) -> Vec<i64> {
    let share = if is_weak { SHARE_OF_WEAK } else { SHARE };
    let mut worth: HashMap<i64, f64> = HashMap::new();
    for (list, share) in [(by_word, 1.0 - share), (near, share)] {
        let of = |at: usize| share / (PLACE + at as f64 + 1.0);
        // What a page has for being in the list, over one that is not.
        for (at, page) in list.iter().enumerate() {
            *worth.entry(*page).or_default() += of(at) - of(list.len());
        }
    }
    let mut seen = HashSet::new();
    let mut all: Vec<i64> = (by_word.iter().chain(near).copied())
        .filter(|page| seen.insert(*page))
        .collect();
    all.sort_by(|a, b| worth[b].total_cmp(&worth[a]));
    all
}

#[cfg(test)]
mod tests;
