//! The timeline: the brain's days along the sky's foot, two ends to drag
//! over them, and in a sheet beside the sky the pages changed between the
//! two, each with its old and new words.
//!
//! The days are read once and answer the hand by themselves: the bars, what
//! is lit in the sky and which pages are listed. How often each page
//! changed, and its words, the brain is asked for once the hand rests, and
//! an answer counts only while its question still stands.

use super::*;
use crate::history::{self, History};
use ahjo_app_kit::link::server::OLDER;
use ahjo_app_kit::widgets::day_range::{self, Day, End, Press, Range, Strip};
use ahjo_app_kit::widgets::drag::Held;
use ahjo_app_kit::widgets::merge::{self, Merge};
use ahjo_app_kit::widgets::pick::{Highlight, Keyed};
use ahjo_brain_contract::pages::{Became, DaySpan, DaysListed, SpanShown};
use std::cell::Cell;
use tokens::{days as d, reader as r};

mod drawn;
mod summed;

pub(super) use summed::Sum;
use summed::{Quote, Summing};

pub(super) enum Timeline {
    Reading,
    Failed(Error),
    /// Nothing was ever done to a page of this brain.
    Empty,
    Ready(Box<Slider>),
}

pub(super) struct Slider {
    history: History,
    /// The time zone whose days these are, and the last one begun in it.
    zone: String,
    today: Day,
    /// The last day the strip shows.
    last: Day,
    /// Per day of `history`, the pages worked on that the sky has.
    pages: Vec<Vec<usize>>,
    range: Range,
    held: Held<Press>,
    list: Rc<List>,
    /// What the brain is asked of `range`, and what it said.
    asked: u64,
    asking: Option<Task<()>>,
    told: Option<Result<SpanShown, Error>>,
    is_desk_open: bool,
    /// The row pointed at or stood on.
    lit: Highlight<Key>,
    /// The hand is in the list, whose rows stay where they are until it has
    /// left.
    is_held: bool,
    scroll: UniformListScrollHandle,
    opened: Option<Opened>,
    summing: Summing,
    /// The statement of the answer pointed at or stood on.
    stated: Highlight<usize>,
    /// The keys stand on what asks the agent, and on no row.
    is_on_question: bool,
    playing: Option<Playing>,
    /// The sky as it was before, which closing brings back.
    camera: Camera,
}

/// The pages changed in the days chosen, the most changed first.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct List {
    pub pages: Vec<Row>,
    /// Those that Ahjo Desk wrote, which the user did not work on as pages.
    pub desk: Vec<Row>,
}

/// Which page a row is of. One that was deleted and one that was moved to
/// its path since share the path, and are told apart by their order in the
/// brain's answer: the one there last is first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Key {
    pub path: String,
    pub nth: usize,
}

impl Key {
    /// Those of `paths`, in their order.
    fn all<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<Key> {
        let mut seen: HashMap<&str, usize> = HashMap::new();
        paths
            .map(|path| {
                let next = seen.entry(path).or_default();
                let nth = std::mem::replace(next, *next + 1);
                Key {
                    path: path.to_owned(),
                    nth,
                }
            })
            .collect()
    }

    /// Its page in the sky; one whose path another has now is not there.
    fn page(&self, corpus: &Corpus) -> Option<usize> {
        corpus.by_path(&self.path).filter(|_| self.nth == 0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub key: Key,
    pub title: String,
    /// It in the sky; none when it is gone.
    pub page: Option<usize>,
    /// Once the brain has told.
    pub changes: Option<usize>,
    pub is_deleted: bool,
}

/// A page of the list, opened on what changed in it.
struct Opened {
    key: Key,
    title: String,
    /// The words it is opened at, and whether they are yet to be brought
    /// into view.
    quote: Option<Quote>,
    reveal: Rc<Cell<bool>>,
    asked: u64,
    asking: Option<Task<()>>,
    change: Option<Result<Rc<Change>, Error>>,
    scroll: ScrollHandle,
}

/// What came of one page in the days chosen.
#[derive(Debug, PartialEq)]
struct Change {
    /// What became of it, in a line or two.
    says: Vec<String>,
    /// Its words then and now, if they differ.
    words: Option<Merge>,
    /// Where those have the words it was opened at.
    quoted: Arc<[(usize, std::ops::Range<usize>)]>,
    /// It was opened at words that those do not have.
    is_quote_missing: bool,
}

/// What the brain says of the days chosen, or of the page opened.
enum Told {
    Days(SpanShown),
    Page(Change),
}

/// The days chosen, played one after another.
struct Playing {
    /// Those something was done.
    days: Vec<Day>,
    /// Per page of the sky, the days it was worked on, as indices of `days`.
    touched: HashMap<usize, Vec<usize>>,
    /// Where it stands in `days`.
    at: f32,
    /// Running since then, from there.
    since: Option<(Instant, f32)>,
}

impl Playing {
    fn new(days: Vec<Day>) -> Playing {
        Playing {
            days,
            touched: HashMap::new(),
            at: 0.,
            since: Some((Instant::now(), 0.)),
        }
    }

    /// Finds the pages of its days; `pages` are those of each day of
    /// `history`.
    fn found(&mut self, history: &History, pages: &[Vec<usize>]) {
        self.touched.clear();
        for (i, &day) in self.days.iter().enumerate() {
            let on = history.within(Range::between(day, day));
            for &page in pages[on].iter().flatten() {
                self.touched.entry(page).or_default().push(i);
            }
        }
    }

    /// Played on to now; whether there is more to come.
    fn advance(&mut self) -> bool {
        if let Some((since, from)) = self.since {
            self.at = from + since.elapsed().as_secs_f32() * 1000. / motion::PLAYED_DAY;
        }
        self.at < self.days.len() as f32
    }

    /// Days worked on since `page` was last touched, as it stands.
    fn since(&self, page: usize) -> Option<f32> {
        let days = self.touched.get(&page)?;
        let upto = days.partition_point(|&day| day as f32 <= self.at);
        upto.checked_sub(1).map(|i| self.at - days[i] as f32)
    }

    fn day(&self) -> Option<Day> {
        self.days.get(self.at as usize).copied()
    }
}

/// How the timeline lights the sky.
pub(super) struct Lit {
    /// Per page, how much of its light it has.
    pub warmth: Vec<f32>,
    /// Per page, days since the one it was worked on, while it still flares.
    pub flares: Vec<Option<f32>>,
    /// Per system, whether pages of it changed.
    pub systems: Vec<bool>,
    /// The most changed pages, and the one its row points at.
    pub ringed: HashSet<usize>,
    pub pointed: Option<usize>,
    /// The day being played names its pages.
    pub is_playing: bool,
}

impl List {
    /// The pages of `history` in `range`: as `told`, or, until it is, as the
    /// days alone tell it.
    fn new(history: &History, range: Range, told: Option<&SpanShown>, corpus: &Corpus) -> List {
        let stem = |path: &str| corpus::slug_of_path(path);
        let mut of_desk = OfDesk::new(corpus);
        let mut rows: Vec<(usize, bool, Row)> = match told {
            Some(told) => (told.pages.iter())
                .zip(Key::all(told.pages.iter().map(|it| it.path.as_str())))
                .map(|(it, key)| {
                    let row = Row {
                        title: match it.title.as_str() {
                            "" => stem(&it.path),
                            title => title.to_owned(),
                        },
                        page: key.page(corpus),
                        key,
                        changes: Some(it.commits.len()),
                        is_deleted: it.became == Became::Deleted,
                    };
                    // Of a page made and deleted on these days the brain
                    // has no words, and so not whose it was.
                    let is_unknown = row.is_deleted && it.title.is_empty();
                    let is_desk = it.is_desk || is_unknown && of_desk.was(&it.path);
                    (it.commits.len(), is_desk, row)
                })
                .collect(),
            None => (history.touched(range).into_iter())
                .map(|(path, days)| {
                    let page = corpus.by_path(path);
                    let known = page.map(|p| &corpus.pages[p]);
                    let row = Row {
                        key: Key {
                            path: path.to_owned(),
                            nth: 0,
                        },
                        title: known.map_or_else(|| stem(path), |it| it.title.clone()),
                        page,
                        changes: None,
                        is_deleted: false,
                    };
                    let is_desk = match known {
                        Some(page) => page.origin == DESK,
                        None => of_desk.was(path),
                    };
                    (days, is_desk, row)
                })
                .collect(),
        };
        rows.sort_by(|(n, _, a), (m, _, b)| {
            m.cmp(n)
                .then_with(|| (&a.title, &a.key).cmp(&(&b.title, &b.key)))
        });
        let mut list = List::default();
        for (_, is_desk, row) in rows {
            match is_desk {
                true => list.desk.push(row),
                false => list.pages.push(row),
            }
        }
        list
    }

    /// The same pages, those that `old` has in the places they had there,
    /// and the others after them.
    fn placed_as(mut self, old: &List) -> List {
        for (rows, old) in [(&mut self.pages, &old.pages), (&mut self.desk, &old.desk)] {
            let places: HashMap<&Key, usize> = (old.iter().enumerate())
                .map(|(at, row)| (&row.key, at))
                .collect();
            rows.sort_by_key(|row| *places.get(&row.key).unwrap_or(&usize::MAX));
        }
        self
    }

    /// What the sheet has under its head, line by line.
    fn lines(&self, is_desk_open: bool, reordered: usize) -> Vec<Line> {
        let mut lines: Vec<Line> = (0..self.pages.len()).map(Line::Page).collect();
        if !self.desk.is_empty() {
            lines.extend([Line::Gap, Line::Desk]);
            if is_desk_open {
                lines.extend((0..self.desk.len()).map(Line::Record));
            }
        }
        if reordered > 0 {
            lines.extend([Line::Gap, Line::Reordered(reordered)]);
        }
        lines
    }
}

/// A line of the list, each as high as the next.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    /// One of the list's pages, or of the desk's records.
    Page(usize),
    Record(usize),
    Gap,
    /// How many records of the desk there are, and what shows them.
    Desk,
    /// How many commits are left out of the counts.
    Reordered(usize),
}

/// What a page that Ahjo Desk wrote has as its origin.
const DESK: &str = "desk";

/// Whether a page that is gone was Desk's, as its folder tells: the nearest
/// one that still has pages, most of them Desk's or not.
struct OfDesk<'a> {
    corpus: &'a Corpus,
    folders: HashMap<String, Option<bool>>,
}

impl<'a> OfDesk<'a> {
    fn new(corpus: &'a Corpus) -> OfDesk<'a> {
        OfDesk {
            corpus,
            folders: HashMap::new(),
        }
    }

    fn was(&mut self, path: &str) -> bool {
        let mut at = path;
        while let Some((folder, _)) = at.rsplit_once('/') {
            if let Some(is_desks) = self.is_desks(folder) {
                return is_desks;
            }
            at = folder;
        }
        false
    }

    /// None of a folder without pages.
    fn is_desks(&mut self, folder: &str) -> Option<bool> {
        if let Some(known) = self.folders.get(folder) {
            return *known;
        }
        let is_in =
            |path: &str| (path.strip_prefix(folder)).is_some_and(|rest| rest.starts_with('/'));
        let (mut all, mut desks) = (0, 0);
        for page in self.corpus.pages.iter().filter(|it| is_in(&it.path)) {
            all += 1;
            desks += usize::from(page.origin == DESK);
        }
        let is_desks = (all > 0).then_some(desks * 2 > all);
        self.folders.insert(folder.to_owned(), is_desks);
        is_desks
    }
}

impl Change {
    /// What `told` says of the page it was asked for.
    fn new(told: SpanShown, key: &Key, quote: Option<&Quote>, today: Day) -> Change {
        let keys = Key::all(told.pages.iter().map(|it| it.path.as_str()));
        let at = keys.iter().position(|it| it == key);
        // One that went by this path then has another now.
        let at = at.or((key.nth == 0).then_some(0));
        let Some(page) = at.and_then(|at| told.pages.get(at)) else {
            return Change {
                says: vec!["It did not change on these days.".into()],
                words: None,
                quoted: Arc::default(),
                is_quote_missing: quote.is_some(),
            };
        };
        let by: HashMap<&str, _> = (told.commits.iter())
            .map(|it| (it.commit.as_str(), it))
            .collect();
        // The newest first.
        let commits: Vec<_> = (page.commits.iter())
            .filter_map(|it| by.get(it.as_str()).copied())
            .collect();
        let day = |commit: Option<&&ahjo_brain_contract::pages::SpannedCommit>| {
            commit
                .and_then(|it| history::day_of(&it.day))
                .map(|day| format!(" on {}", history::day_words(day, today)))
                .unwrap_or_default()
        };
        let (first, last) = (day(commits.last()), day(commits.first()));
        let times = match page.commits.len() {
            1 => "once".to_owned(),
            n => format!("{n} times"),
        };
        let mut became = match (&page.became, page.moved_from.as_deref()) {
            // It was not there when the days began.
            (Became::Deleted, _) if page.before.is_none() => match first == last {
                true => format!(
                    "Made and deleted{last}. It was never there at the end of a day, so \
                         there are no words of it to show."
                ),
                false => format!(
                    "Made{first} and deleted{last}. To see its words, choose days that end \
                         before it was deleted."
                ),
            },
            (Became::Deleted, _) => format!("Deleted{last}."),
            (Became::Made, _) if page.commits.len() == 1 => format!("Made{first}."),
            (Became::Made, _) => {
                format!("Made{first}, the first of {} changes.", page.commits.len())
            }
            (Became::Moved, Some(from)) => format!("Moved here from {from}. Changed {times}."),
            _ => format!("Changed {times}."),
        };
        let (was, is) = (words(page.before.as_deref()), words(page.after.as_deref()));
        let differ = was.1 != is.1;
        if page.before.is_some() && page.after.is_some() {
            became.push_str(match (was.0 != is.0, differ) {
                (false, false) => " Its words are the same at both ends of these days.",
                (true, false) => " Only its header differs.",
                _ => "",
            });
        }
        let who: Vec<Option<&str>> = commits.iter().map(|it| it.by.as_deref()).collect();
        let shown = |was: &str, is: &str| {
            let words = (was != is).then(|| Merge::of(was, was, is))?;
            let quoted = quote.map(|quote| summed::find(&words.rows(), quote));
            Some((words, quoted))
        };
        let whole = || {
            let of = |then: &Option<String>| then.clone().unwrap_or_default();
            shown(&of(&page.before), &of(&page.after))
        };
        // The header is shown only where nothing else differs, or where the
        // words are that it is opened at.
        let words = match differ {
            true => match shown(was.1, is.1) {
                Some((_, Some(quoted))) if quoted.is_empty() => whole(),
                words => words,
            },
            false => shown(was.0, is.0),
        };
        let (words, quoted) = words.unzip();
        let quoted = quoted.flatten().unwrap_or_default();
        Change {
            says: vec![became, history::who(&who)],
            words,
            is_quote_missing: quote.is_some() && quoted.is_empty(),
            quoted: quoted.into(),
        }
    }
}

/// A page's header, and its words without it.
fn words(text: Option<&str>) -> (&str, &str) {
    let text = text.unwrap_or_default();
    let body = front::split(text).1;
    (&text[..text.len() - body.len()], body.trim_start())
}

/// This machine's time zone, whose days the timeline has.
fn zone() -> String {
    let zone = jiff::tz::TimeZone::system();
    zone.iana_name().map_or_else(
        || {
            log::warn!("this machine names no time zone: the timeline's days are UTC's");
            "UTC".to_owned()
        },
        str::to_owned,
    )
}

/// The time zone here, and the day it is in it.
pub(super) fn clock() -> (String, Day) {
    let zone = zone();
    let day = day_in(&zone);
    (zone, day)
}

/// The day it is now in `zone`.
fn day_in(zone: &str) -> Day {
    let zone = jiff::tz::TimeZone::get(zone).unwrap_or_else(|_| jiff::tz::TimeZone::system());
    let date = jiff::Timestamp::now().to_zoned(zone).date();
    history::day_of(&date.to_string()).unwrap_or_default()
}

/// `1 change`, `3 changes`.
fn count(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

impl Slider {
    fn new(
        history: History,
        (zone, today): (String, Day),
        data: &Data,
        camera: Camera,
        cx: &mut App,
    ) -> Slider {
        let last = history.strip().last();
        let mut slider = Slider {
            range: history.held(Range::between(last - d::OPENING + 1, last)),
            history,
            zone,
            today,
            last,
            pages: vec![],
            held: Held::new(cx),
            list: Rc::default(),
            asked: 0,
            asking: None,
            told: None,
            is_desk_open: false,
            lit: Highlight::new(),
            is_held: false,
            scroll: UniformListScrollHandle::new(),
            opened: None,
            summing: Summing::default(),
            stated: Highlight::new(),
            is_on_question: false,
            playing: None,
            camera,
        };
        slider.found_in(data);
        slider
    }

    /// The days were read again; a strip that stood at the last one still
    /// does.
    fn read_again(&mut self, history: History, (zone, today): (String, Day), data: &Data) {
        let range = history.held(self.range);
        // The days of another time zone are others too.
        if std::mem::replace(&mut self.range, range) != range || self.zone != zone {
            self.left();
        }
        let was_last = self.last == self.history.strip().last();
        (self.history, self.zone, self.today) = (history, zone, today);
        if was_last {
            self.last = self.history.strip().last();
        }
        self.turn(0);
        self.found_in(data);
    }

    /// Other days are chosen: what was told of the ones before is not
    /// theirs.
    fn left(&mut self) {
        self.told = None;
        self.summing = Summing::Unasked;
        self.is_on_question = false;
        if let Some(opened) = &mut self.opened {
            opened.change = None;
            // The words were of those days.
            opened.quote = None;
        }
    }

    /// The days chosen, as the brain is asked for them.
    fn span(&self) -> DaySpan {
        DaySpan {
            from: Some(history::iso(self.range.from)),
            to: Some(history::iso(self.range.to)),
            zone: self.zone.clone(),
        }
    }

    /// The days the strip shows: the last weeks up to [`Self::last`], or
    /// all there are.
    fn strip(&self) -> Strip {
        let first = (self.last - d::SHOWN + 1).max(self.history.first);
        Strip {
            first,
            count: (self.last - first + 1) as usize,
        }
    }

    /// Moves the strip by some days, as far as there are any.
    fn turn(&mut self, by: Day) {
        let whole = self.history.whole();
        let least = (whole.from + d::SHOWN - 1).min(whole.to);
        self.last = (self.last + by).clamp(least, whole.to);
    }

    /// Brings `day` onto the strip.
    fn show(&mut self, day: Day) {
        let strip = self.strip();
        self.turn((day - strip.last()).max(0) + (day - strip.first).min(0));
    }

    /// Finds its pages in the sky, which was read again.
    fn found_in(&mut self, data: &Data) {
        let find = |paths: &Vec<String>| -> Vec<usize> {
            (paths.iter())
                .filter_map(|path| data.corpus.by_path(path))
                .collect()
        };
        self.pages = (self.history.days.iter().map(|day| find(&day.pages))).collect();
        if let Some(playing) = &mut self.playing {
            playing.found(&self.history, &self.pages);
        }
        self.relist(data);
    }

    fn relist(&mut self, data: &Data) {
        let told = self.told.as_ref().and_then(|told| told.as_ref().ok());
        let list = List::new(&self.history, self.range, told, &data.corpus);
        // Under a hand no row moves.
        self.list = Rc::new(match self.is_held {
            true => list.placed_as(&self.list),
            false => list,
        });
    }

    /// What changed in the page opened has come, or has not. What was read
    /// of it before stands until something else has come.
    fn changed(&mut self, change: Result<Change, Error>) {
        let Some(opened) = &mut self.opened else {
            return;
        };
        match (change, &opened.change) {
            (Ok(new), Some(Ok(old))) if **old == new => {}
            (Err(error), Some(Ok(_))) => {
                log::warn!("what changed was not read again: {}", error.message);
            }
            (change, _) => opened.change = Some(change.map(Rc::new)),
        }
    }

    /// The rows the list shows, in their order.
    fn rows(&self) -> impl Iterator<Item = &Row> {
        let desk = self.list.desk.iter().filter(|_| self.is_desk_open);
        self.list.pages.iter().chain(desk)
    }

    fn row(&self, key: &Key) -> Option<&Row> {
        self.rows().find(|row| row.key == *key)
    }

    fn lines(&self) -> Vec<Line> {
        let told = self.told.as_ref().and_then(|told| told.as_ref().ok());
        let reordered = told.map_or(0, |told| told.reordered);
        self.list.lines(self.is_desk_open, reordered)
    }

    /// Brings the row lit by a key into view.
    fn reveal(&self) {
        let is_lit = |row: &Row| self.lit.lit() == Some(&row.key);
        let at = self.lines().iter().position(|line| match *line {
            Line::Page(at) => is_lit(&self.list.pages[at]),
            Line::Record(at) => is_lit(&self.list.desk[at]),
            _ => false,
        });
        if let Some(at) = at {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    /// The days of the range on which something was done.
    fn worked(&self) -> Vec<Day> {
        (self.history.within(self.range))
            .filter(|&day| self.history.days[day].count() > 0)
            .map(|day| self.history.first + day as Day)
            .collect()
    }

    /// What the sheet's head and the words under the strip say.
    fn title(&self) -> String {
        history::words(self.range, self.today)
    }

    fn lit(&self, data: &Data) -> Lit {
        let n = data.corpus.pages.len();
        let mut lit = Lit {
            warmth: vec![0.; n],
            flares: vec![None; n],
            systems: vec![false; data.sky.systems.len()],
            ringed: HashSet::new(),
            pointed: None,
            is_playing: self.playing.is_some(),
        };
        if let Some(playing) = &self.playing {
            for &page in playing.touched.keys() {
                if let Some(since) = playing.since(page) {
                    lit.warmth[page] = motion::PLAYED_COOL.powf(since);
                    lit.flares[page] = Some(since).filter(|since| *since < 1.);
                }
            }
        } else {
            for &page in self.pages[self.history.within(self.range)].iter().flatten() {
                lit.warmth[page] = 1.;
            }
            let ringed = match self.sum() {
                Some(sum) => self.pages_of(sum, &data.corpus),
                None => (self.list.pages.iter())
                    .filter_map(|row| row.page)
                    .collect(),
            };
            lit.ringed = ringed.into_iter().take(k::NAMED_MOST).collect();
            lit.pointed = match (&self.opened, self.sum()) {
                (Some(opened), _) => opened.key.page(&data.corpus),
                (None, Some(sum)) => self.page_stated(sum, &data.corpus),
                (None, None) => (self.lit.lit()).and_then(|key| key.page(&data.corpus)),
            };
        }
        for (page, warmth) in lit.warmth.iter().enumerate() {
            // Desk's records are not what makes a subject worked on.
            if *warmth > 0.5 && data.corpus.pages[page].origin != DESK {
                lit.systems[data.sky.stars[page].system] = true;
            }
        }
        lit
    }
}

impl BrainApp {
    pub(super) fn slider(&self) -> Option<&Slider> {
        match &self.timeline {
            Some(Timeline::Ready(slider)) => Some(slider),
            _ => None,
        }
    }

    fn slider_mut(&mut self) -> Option<&mut Slider> {
        match &mut self.timeline {
            Some(Timeline::Ready(slider)) => Some(slider),
            _ => None,
        }
    }

    /// The timeline shows: a page read over it hides it until it is closed.
    pub(super) fn on_days(&self) -> bool {
        self.timeline.is_some() && self.reading.is_none()
    }

    /// Opens the timeline over the sky, comes back to it from a page read
    /// over it, or closes it.
    pub(super) fn toggle_timeline(&mut self, cx: &mut Context<Self>) {
        if self.timeline.is_some() && self.reading.is_some() {
            self.close(cx);
            return cx.notify();
        }
        if self.timeline.is_some() {
            return self.close_timeline(cx);
        }
        if self.data.is_none() || self.away_from.is_some() {
            return;
        }
        // What it lights is the sky, not a page's orbit.
        if self.reading.is_some() {
            self.close(cx);
        }
        self.leave_field = true;
        self.timeline = Some(Timeline::Reading);
        self.read_days(cx);
        cx.notify();
    }

    pub(super) fn close_timeline(&mut self, cx: &mut Context<Self>) {
        let camera = self.slider().map(|slider| slider.camera);
        self.timeline = None;
        if let Some(camera) = camera {
            self.fly(camera);
        }
        cx.notify();
    }

    /// Asks for the brain's days, for a timeline opened or one whose brain
    /// changed.
    fn read_days(&mut self, cx: &mut Context<Self>) {
        self.days_read += 1;
        let (asked, brain, now) = (self.days_read, self.brain.clone(), clock());
        self.days_as_of = Some(now.clone());
        cx.spawn(async move |me, cx| {
            let read = off(async move { brain.days(&now.0).await }).await;
            let _ = me.update(cx, |me, cx| {
                if me.days_read == asked && me.timeline.is_some() {
                    me.days_came(read, cx);
                }
            });
        })
        .detach();
    }

    /// Reads the days again if it is another day than when they were read, or
    /// another time zone. Asked where the timeline is used, so that nothing
    /// has to wake at midnight.
    pub(super) fn mind_the_day(&mut self, cx: &mut Context<Self>) {
        if self.slider().is_some() && self.days_as_of.as_ref() != Some(&clock()) {
            self.read_days(cx);
        }
    }

    fn days_came(&mut self, read: Result<DaysListed, Error>, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let read = read.map(|listed| {
            // A node that reads the brain itself names none: its days are
            // UTC's.
            let zone = match listed.zone.as_str() {
                "" => "UTC".to_owned(),
                zone => zone.to_owned(),
            };
            let today = day_in(&zone);
            Some((History::new(listed, today)?, (zone, today)))
        });
        cx.notify();
        if let Some(slider) = self.slider_mut() {
            match read {
                Ok(Some((history, now))) => {
                    slider.read_again(history, now, &data);
                    self.ask_of_days(cx);
                }
                Ok(None) => {}
                // The days as last read still stand.
                Err(error) => log::warn!("the days were not read again: {}", error.message),
            }
            return;
        }
        self.timeline = Some(match read {
            Err(error) => Timeline::Failed(error),
            Ok(None) => Timeline::Empty,
            Ok(Some((history, now))) => {
                let slider = Slider::new(history, now, &data, self.camera, cx);
                Timeline::Ready(Box::new(slider))
            }
        });
        if self.slider().is_some() {
            // The whole sky again, in the room it now has.
            self.frame_everything();
            self.ask_of_days(cx);
        }
    }

    /// The brain was read again: its pages may be others.
    pub(super) fn timeline_again(&mut self, data: &Data, cx: &mut Context<Self>) {
        if let Some(slider) = self.slider_mut() {
            slider.found_in(data);
            self.read_days(cx);
        }
    }

    /// The days chosen on the strip; let go, they are all that it shows.
    pub(super) fn choose_days(&mut self, range: Option<Range>, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(slider) = self.slider_mut() else {
            return;
        };
        let range = range.unwrap_or_else(|| {
            let strip = slider.strip();
            Range::between(strip.first, strip.last())
        });
        if range == slider.range {
            return;
        }
        slider.range = range;
        slider.playing = None;
        slider.left();
        slider.lit.set(None);
        slider.is_held = false;
        slider.scroll.scroll_to_item(0, ScrollStrategy::Top);
        slider.relist(&data);
        self.ask_of_days(cx);
        self.mind_the_day(cx);
        cx.notify();
    }

    /// Asks the brain about the days chosen, once they rest: how often each
    /// page changed, and the words of the page opened.
    fn ask_of_days(&mut self, cx: &mut Context<Self>) {
        self.days_asked += 1;
        let asked = self.days_asked;
        let Some(slider) = self.slider_mut() else {
            return;
        };
        slider.asked = asked;
        let asking = self.ask_span(asked, None, cx);
        if let Some(slider) = self.slider_mut() {
            slider.asking = asking;
        }
        self.ask_of_page(cx);
    }

    fn ask_of_page(&mut self, cx: &mut Context<Self>) {
        self.days_asked += 1;
        let asked = self.days_asked;
        let opened = self.slider_mut().and_then(|it| it.opened.as_mut());
        let Some(opened) = opened else { return };
        opened.asked = asked;
        let page = (opened.key.clone(), opened.quote.clone());
        let asking = self.ask_span(asked, Some(page), cx);
        if let Some(opened) = self.slider_mut().and_then(|it| it.opened.as_mut()) {
            opened.asking = asking;
        }
    }

    /// Asks once the days have rested, for as long as the task is kept: other
    /// days chosen meanwhile take its place, and it is never sent. The wait is
    /// off the thread that draws, so that a slow frame does not hold it up.
    fn ask_span(
        &self,
        asked: u64,
        page: Option<(Key, Option<Quote>)>,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        let slider = self.slider()?;
        let (span, today, brain) = (slider.span(), slider.today, self.brain.clone());
        let rest = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(motion::SEARCH_WAIT));
        let told = cx.background_spawn(async move {
            rest.await;
            off(async move {
                let told = brain
                    .span(span, page.as_ref().map(|(key, _)| key.path.clone()))
                    .await?;
                // Two long texts take a while to compare.
                Ok(match page {
                    Some((key, quote)) => {
                        Told::Page(Change::new(told, &key, quote.as_ref(), today))
                    }
                    None => Told::Days(told),
                })
            })
            .await
        });
        Some(cx.spawn(async move |me, cx| {
            let told = told.await;
            let _ = me.update(cx, |me, cx| me.span_came(asked, told, cx));
        }))
    }

    /// What was asked for under `asked` is still what is shown.
    fn still_asks(&self, asked: u64) -> bool {
        self.slider().is_some_and(|it| {
            it.asked == asked || it.opened.as_ref().is_some_and(|it| it.asked == asked)
        })
    }

    fn span_came(&mut self, asked: u64, told: Result<Told, Error>, cx: &mut Context<Self>) {
        // Other days were chosen meanwhile, or another page.
        if !self.still_asks(asked) {
            return;
        }
        let data = self.data.clone();
        let (Some(slider), Some(data)) = (self.slider_mut(), data) else {
            return;
        };
        let is_days = slider.asked == asked;
        match told {
            Ok(Told::Days(told)) => {
                slider.told = Some(Ok(told));
                slider.relist(&data);
            }
            Err(error) if is_days => match &slider.told {
                // What was told of these days before still stands.
                Some(Ok(_)) => log::warn!("the changes were not counted again: {}", error.message),
                _ => slider.told = Some(Err(error)),
            },
            Ok(Told::Page(change)) => slider.changed(Ok(change)),
            Err(error) => slider.changed(Err(error)),
        }
        cx.notify();
    }

    /// Opens a row on what changed in its page; as it is now, where the
    /// brain cannot tell its changes.
    fn open_row(&mut self, key: &Key, cx: &mut Context<Self>) {
        let Some(slider) = self.slider_mut() else {
            return;
        };
        let Some(row) = slider.row(key).cloned() else {
            return;
        };
        slider.lit.point(row.key.clone());
        let is_older = matches!(&slider.told, Some(Err(error)) if error.code == OLDER);
        if let (true, Some(page)) = (is_older, row.page) {
            return self.open(page, cx);
        }
        self.open_changed(row.key, row.title, None, cx);
    }

    /// Shows what changed in one page, from the words of `quote` if any.
    fn open_changed(
        &mut self,
        key: Key,
        title: String,
        quote: Option<Quote>,
        cx: &mut Context<Self>,
    ) {
        let Some(slider) = self.slider_mut() else {
            return;
        };
        slider.playing = None;
        slider.opened = Some(Opened {
            key,
            title,
            reveal: Rc::new(Cell::new(quote.is_some())),
            quote,
            asked: 0,
            asking: None,
            change: None,
            scroll: ScrollHandle::new(),
        });
        self.ask_of_page(cx);
        cx.notify();
    }

    /// The pointer moved over a row.
    fn point_at(&mut self, row: &Key, cx: &mut Context<Self>) {
        if let Some(slider) = self.slider_mut() {
            slider.is_held = true;
            slider.is_on_question = false;
            if slider.lit.point(row.clone()) {
                cx.notify();
            }
        }
    }

    /// The pointer is elsewhere than in the list: its rows take their order.
    fn left_list(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let (Some(slider), Some(data)) = (self.slider_mut(), data) else {
            return;
        };
        if std::mem::take(&mut slider.is_held) {
            slider.relist(&data);
            cx.notify();
        }
    }

    fn close_row(&mut self, cx: &mut Context<Self>) {
        if let Some(slider) = self.slider_mut() {
            slider.opened = None;
            cx.notify();
        }
    }

    fn turn_strip(&mut self, by: Day, cx: &mut Context<Self>) {
        if let Some(slider) = self.slider_mut() {
            slider.turn(by);
            cx.notify();
        }
        self.mind_the_day(cx);
    }

    /// Plays the days chosen, holds them where they stand, or goes on.
    pub(super) fn play_pause(&mut self, cx: &mut Context<Self>) {
        let Some(slider) = self.slider_mut() else {
            return;
        };
        match &mut slider.playing {
            Some(playing) => {
                playing.since = match playing.since {
                    Some(_) => None,
                    None => Some((Instant::now(), playing.at)),
                }
            }
            None => {
                let days = slider.worked();
                if days.len() < 2 {
                    return;
                }
                slider.show(days[0]);
                let mut playing = Playing::new(days);
                playing.found(&slider.history, &slider.pages);
                slider.playing = Some(playing);
            }
        }
        self.mind_the_day(cx);
        cx.notify();
    }

    /// How the sky is lit this frame, and whether that moves on by itself.
    pub(super) fn timeline_lit(&mut self, data: &Data) -> (Option<Lit>, bool) {
        let is_shown = self.on_days();
        let Some(slider) = self.slider_mut().filter(|_| is_shown) else {
            return (None, false);
        };
        let mut is_moving = false;
        if let Some(playing) = &mut slider.playing {
            is_moving = playing.since.is_some();
            let was = playing.day();
            let goes_on = playing.advance();
            let day = playing.day().filter(|_| playing.day() != was);
            if !goes_on {
                slider.playing = None;
            }
            if let Some(day) = day {
                slider.show(day);
            }
        }
        (Some(slider.lit(data)), is_moving)
    }

    /// A key while the timeline is open and no page is read over it.
    /// Whether it took it.
    pub(super) fn timeline_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let m = e.keystroke.modifiers;
        if m.control || m.platform || m.alt {
            return false;
        }
        let Some(slider) = self.slider_mut() else {
            return false;
        };
        let key = e.keystroke.key.as_str();
        // The last day chosen, or with Shift the first, a day at a time, as
        // in Ahjo Swarm's Issues.
        if let "left" | "right" = key {
            let end = if m.shift { End::From } else { End::To };
            let by = if key == "left" { -1 } else { 1 };
            let range = slider.range.nudged(end, by, slider.history.strip());
            slider.show(match end {
                End::From => range.from,
                End::To => range.to,
            });
            self.choose_days(Some(range), cx);
            cx.notify();
            return true;
        }
        let page = |scroll: &ScrollHandle| f32::from(scroll.bounds().size.height) * d::PAGE;
        if let Some(opened) = &slider.opened {
            let by = match key {
                "down" => r::BODY_LINE * 2.,
                "up" => r::BODY_LINE * -2.,
                "pagedown" => page(&opened.scroll),
                "pageup" => -page(&opened.scroll),
                "home" => f32::MIN,
                "end" => f32::MAX,
                "backspace" => {
                    self.close_row(cx);
                    return true;
                }
                "space" => return true,
                _ => return false,
            };
            scrolled(&opened.scroll, by);
            cx.notify();
            return true;
        }
        if self.question_key(key, cx) {
            return true;
        }
        let Some(slider) = self.slider_mut() else {
            return false;
        };
        if slider.sum().is_some() {
            return self.sum_key(key, cx);
        }
        let order: Vec<Key> = slider.rows().map(|row| row.key.clone()).collect();
        match slider.lit.key(&order, key) {
            Some(Keyed::Lit) => {
                slider.is_held = true;
                slider.reveal();
                cx.notify();
                return true;
            }
            Some(Keyed::Took(row)) => {
                self.open_row(&row, cx);
                return true;
            }
            None => {}
        }
        let base = slider.scroll.0.borrow().base_handle.clone();
        match key {
            "space" => self.play_pause(cx),
            "pagedown" => scrolled(&base, page(&base)),
            "pageup" => scrolled(&base, -page(&base)),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Escape lets go of what opened last.
    pub(super) fn timeline_escape(&mut self, cx: &mut Context<Self>) {
        if self.slider().is_some_and(|it| it.opened.is_some()) {
            self.close_row(cx);
        } else if !self.sum_escape(cx) {
            self.close_timeline(cx);
        }
    }
}

/// Moves what `scroll` holds by `by` pixels, down above zero, as far as it
/// goes.
fn scrolled(scroll: &ScrollHandle, by: f32) {
    let most = f32::from(scroll.max_offset().y);
    let to = (f32::from(scroll.offset().y) - by).clamp(-most, 0.);
    scroll.set_offset(point(px(0.), px(to)));
}

#[cfg(test)]
mod journey;
