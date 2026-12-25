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
use ahjo_app_kit::widgets::day_range::{self, Day, End, Press, Range};
use ahjo_app_kit::widgets::drag::Held;
use ahjo_app_kit::widgets::merge::{self, Merge};
use ahjo_brain_contract::pages::{Became, DaySpan, DaysListed, SpanShown};
use tokens::{days as d, reader as r};

mod drawn;

pub(super) enum Timeline {
    Reading,
    Failed(Error),
    /// Nothing was ever done to a page of this brain.
    Empty,
    Ready(Box<Slider>),
}

pub(super) struct Slider {
    history: History,
    /// The last day the user has begun.
    today: Day,
    /// Per day of `history`, the pages worked on that the sky has.
    pages: Vec<Vec<usize>>,
    range: Range,
    held: Held<Press>,
    list: Rc<List>,
    /// What the brain is asked of `range`, and what it said.
    asked: u64,
    told: Option<Result<SpanShown, Error>>,
    /// How many pages the list shows, and whether the desk's records show.
    most: usize,
    is_desk_open: bool,
    /// The row pointed at or stood on.
    at: Option<usize>,
    scroll: ScrollHandle,
    opened: Option<Opened>,
    playing: Option<Playing>,
    /// The sky as it was before, which closing brings back.
    camera: Camera,
}

/// The pages changed in the days chosen, the most changed first.
#[derive(Debug, Default, PartialEq)]
pub(super) struct List {
    pub pages: Vec<Row>,
    /// Those that Ahjo Desk wrote, which the user did not work on as pages.
    pub desk: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub path: String,
    pub title: String,
    /// It in the sky; none when it is gone.
    pub page: Option<usize>,
    /// Once the brain has told.
    pub changes: Option<usize>,
    pub is_deleted: bool,
}

/// A page of the list, opened on what changed in it.
struct Opened {
    path: String,
    title: String,
    asked: u64,
    change: Option<Result<Rc<Change>, Error>>,
    scroll: ScrollHandle,
}

/// What came of one page in the days chosen.
#[derive(Debug)]
struct Change {
    /// What became of it, in a line or two.
    says: Vec<String>,
    /// Its words then and now, if they differ.
    words: Option<Merge>,
}

/// What the brain says of the days chosen, or of the page opened.
enum Told {
    Days(SpanShown),
    Page(Change),
}

/// The days chosen, played one after another.
struct Playing {
    /// Those something was done, as indices of the history's days.
    days: Vec<usize>,
    /// Per page of the sky, the days it was worked on, as indices of `days`.
    touched: HashMap<usize, Vec<usize>>,
    /// Where it stands in `days`.
    at: f32,
    /// Running since then, from there.
    since: Option<(Instant, f32)>,
}

impl Playing {
    fn new(days: Vec<usize>, pages: &[Vec<usize>]) -> Playing {
        let mut touched: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, &day) in days.iter().enumerate() {
            for &page in &pages[day] {
                touched.entry(page).or_default().push(i);
            }
        }
        Playing {
            days,
            touched,
            at: 0.,
            since: Some((Instant::now(), 0.)),
        }
    }

    /// Played on to now; whether there is more to come.
    fn advance(&mut self) -> bool {
        if let Some((since, from)) = self.since {
            self.at = from + since.elapsed().as_secs_f32() * 1000. / motion::REPLAY_DAY;
        }
        self.at < self.days.len() as f32
    }

    /// Days worked on since `page` was last touched, as it stands.
    fn since(&self, page: usize) -> Option<f32> {
        let days = self.touched.get(&page)?;
        let upto = days.partition_point(|&day| day as f32 <= self.at);
        upto.checked_sub(1).map(|i| self.at - days[i] as f32)
    }

    fn day(&self) -> Option<usize> {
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
        let mut rows: Vec<(usize, bool, Row)> = match told {
            Some(told) => (told.pages.iter())
                .map(|it| {
                    let row = Row {
                        path: it.path.clone(),
                        title: match it.title.as_str() {
                            "" => stem(&it.path),
                            title => title.to_owned(),
                        },
                        page: corpus.by_path(&it.path),
                        changes: Some(it.commits.len()),
                        is_deleted: it.became == Became::Deleted,
                    };
                    (it.commits.len(), it.is_desk, row)
                })
                .collect(),
            None => (history.touched(range).into_iter())
                .map(|(path, days)| {
                    let page = corpus.by_path(path);
                    let known = page.map(|p| &corpus.pages[p]);
                    let row = Row {
                        path: path.to_owned(),
                        title: known.map_or_else(|| stem(path), |it| it.title.clone()),
                        page,
                        changes: None,
                        is_deleted: false,
                    };
                    (days, known.is_some_and(|it| it.origin == DESK), row)
                })
                .collect(),
        };
        rows.sort_by(|(n, _, a), (m, _, b)| {
            m.cmp(n)
                .then_with(|| (&a.title, &a.path).cmp(&(&b.title, &b.path)))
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
}

/// What a page that Ahjo Desk wrote has as its origin.
const DESK: &str = "desk";

impl Change {
    /// What `told` says of the page it was asked for.
    fn new(told: SpanShown, today: Day) -> Change {
        let Some(page) = told.pages.first() else {
            return Change {
                says: vec!["It did not change on these days.".into()],
                words: None,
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
            (Became::Deleted, _) if page.before.is_none() => {
                format!("Made{first} and deleted{last}. Neither end of these days has its words.")
            }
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
        // The header is shown only where nothing else differs.
        let (was, is) = match differ {
            true => (was.1, is.1),
            false => (was.0, is.0),
        };
        Change {
            says: vec![became, history::who(&who)],
            words: (was != is).then(|| Merge::of(was, was, is)),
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

/// `1 change`, `3 changes`.
fn count(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

impl Slider {
    fn new(history: History, today: Day, data: &Data, camera: Camera, cx: &mut App) -> Slider {
        let last = history.strip().last();
        let mut slider = Slider {
            range: history.held(Range::between(last - d::OPENING + 1, last)),
            history,
            today,
            pages: vec![],
            held: Held::new(cx),
            list: Rc::default(),
            asked: 0,
            told: None,
            most: d::ROWS,
            is_desk_open: false,
            at: None,
            scroll: ScrollHandle::new(),
            opened: None,
            playing: None,
            camera,
        };
        slider.found_in(data);
        slider
    }

    /// Finds its pages in the sky, which was read again.
    fn found_in(&mut self, data: &Data) {
        let find = |paths: &Vec<String>| -> Vec<usize> {
            (paths.iter())
                .filter_map(|path| data.corpus.by_path(path))
                .collect()
        };
        self.pages = (self.history.days.iter().map(|day| find(&day.pages))).collect();
        self.playing = None;
        self.relist(data);
    }

    fn relist(&mut self, data: &Data) {
        let told = self.told.as_ref().and_then(|told| told.as_ref().ok());
        let pointed = self.pointed().map(|row| row.path.clone());
        self.list = Rc::new(List::new(&self.history, self.range, told, &data.corpus));
        self.at = pointed.and_then(|path| self.rows().position(|row| row.path == path));
    }

    /// What changed in the page opened has come, or has not.
    fn changed(&mut self, change: Result<Rc<Change>, Error>) {
        if let Some(opened) = &mut self.opened {
            opened.change = Some(change);
        }
    }

    /// The rows the list shows, in their order.
    fn rows(&self) -> impl Iterator<Item = &Row> {
        let desk = self.list.desk.iter().filter(|_| self.is_desk_open);
        self.list.pages.iter().take(self.most).chain(desk)
    }

    fn pointed(&self) -> Option<&Row> {
        self.at.and_then(|at| self.rows().nth(at))
    }

    /// The days of the range on which something was done.
    fn worked(&self) -> Vec<usize> {
        (self.history.within(self.range))
            .filter(|&day| self.history.days[day].count() > 0)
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
                    lit.warmth[page] = motion::REPLAY_COOL.powf(since);
                    lit.flares[page] = Some(since).filter(|since| *since < 1.);
                }
            }
        } else {
            for &page in self.pages[self.history.within(self.range)].iter().flatten() {
                lit.warmth[page] = 1.;
            }
            let ringed = self.list.pages.iter().filter_map(|row| row.page);
            lit.ringed = ringed.take(k::REPLAY_NAMES).collect();
            lit.pointed = match &self.opened {
                Some(opened) => data.corpus.by_path(&opened.path),
                None => self.pointed().and_then(|row| row.page),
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
        let (asked, brain) = (self.days_read, self.brain.clone());
        cx.spawn(async move |me, cx| {
            let read = off(async move { brain.days(&zone()).await }).await;
            let _ = me.update(cx, |me, cx| {
                if me.days_read == asked && me.timeline.is_some() {
                    me.days_came(read, cx);
                }
            });
        })
        .detach();
    }

    fn days_came(&mut self, read: Result<DaysListed, Error>, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let today = history::day(today());
        let read = read.map(|listed| History::new(listed, today));
        cx.notify();
        if let Some(slider) = self.slider_mut() {
            match read {
                Ok(Some(history)) => {
                    let range = history.held(slider.range);
                    if std::mem::replace(&mut slider.range, range) != range {
                        slider.told = None;
                    }
                    slider.history = history;
                    slider.today = today;
                    slider.found_in(&data);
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
            Ok(Some(history)) => {
                let slider = Slider::new(history, today, &data, self.camera, cx);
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

    /// The days chosen on the strip; let go, they are all of them.
    pub(super) fn choose_days(&mut self, range: Option<Range>, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(slider) = self.slider_mut() else {
            return;
        };
        let range = range.unwrap_or(slider.history.whole());
        if range == slider.range {
            return;
        }
        slider.range = range;
        slider.playing = None;
        slider.told = None;
        slider.most = d::ROWS;
        slider.at = None;
        slider.scroll.set_offset(point(px(0.), px(0.)));
        slider.relist(&data);
        self.ask_of_days(cx);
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
        self.ask_span(asked, None, cx);
        self.ask_of_page(cx);
    }

    fn ask_of_page(&mut self, cx: &mut Context<Self>) {
        self.days_asked += 1;
        let asked = self.days_asked;
        let opened = self.slider_mut().and_then(|it| it.opened.as_mut());
        let Some(opened) = opened else { return };
        opened.asked = asked;
        opened.change = None;
        let page = opened.path.clone();
        self.ask_span(asked, Some(page), cx);
    }

    fn ask_span(&mut self, asked: u64, page: Option<String>, cx: &mut Context<Self>) {
        let Some(slider) = self.slider() else { return };
        let (range, today, brain) = (slider.range, slider.today, self.brain.clone());
        cx.spawn(async move |me, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(motion::SEARCH_WAIT))
                .await;
            let stands = me.read_with(cx, |me, _| me.still_asks(asked));
            if !stands.unwrap_or(false) {
                return;
            }
            let is_page = page.is_some();
            let told = off(async move {
                let span = DaySpan {
                    from: Some(history::iso(range.from)),
                    to: Some(history::iso(range.to)),
                    zone: zone(),
                };
                let told = brain.span(span, page).await?;
                // Two long texts take a while to compare.
                Ok(match is_page {
                    true => Told::Page(Change::new(told, today)),
                    false => Told::Days(told),
                })
            })
            .await;
            let _ = me.update(cx, |me, cx| me.span_came(asked, told, cx));
        })
        .detach();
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
            Err(error) if is_days => slider.told = Some(Err(error)),
            Ok(Told::Page(change)) => slider.changed(Ok(Rc::new(change))),
            Err(error) => slider.changed(Err(error)),
        }
        cx.notify();
    }

    /// Opens a row on what changed in its page; as it is now, where the
    /// brain cannot tell its changes.
    fn open_row(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(slider) = self.slider_mut() else {
            return;
        };
        let Some(row) = slider.rows().nth(at).cloned() else {
            return;
        };
        slider.at = Some(at);
        let is_older = matches!(&slider.told, Some(Err(error)) if error.code == OLDER);
        if let (true, Some(page)) = (is_older, row.page) {
            return self.open(page, cx);
        }
        slider.playing = None;
        slider.opened = Some(Opened {
            path: row.path,
            title: row.title,
            asked: 0,
            change: None,
            scroll: ScrollHandle::new(),
        });
        self.ask_of_page(cx);
        cx.notify();
    }

    fn close_row(&mut self, cx: &mut Context<Self>) {
        if let Some(slider) = self.slider_mut() {
            slider.opened = None;
            cx.notify();
        }
    }

    fn point_at_row(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        if let Some(slider) = self.slider_mut().filter(|it| it.at != at) {
            slider.at = at;
            cx.notify();
        }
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
                slider.playing = Some(Playing::new(days, &slider.pages));
            }
        }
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
            if !playing.advance() {
                slider.playing = None;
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
            self.choose_days(Some(range), cx);
            return true;
        }
        let scrolled = |scroll: &ScrollHandle, by: f32| {
            let most = f32::from(scroll.max_offset().y);
            let to = (f32::from(scroll.offset().y) - by).clamp(-most, 0.);
            scroll.set_offset(point(px(0.), px(to)));
        };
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
        match key {
            "space" => self.play_pause(cx),
            "down" | "up" => {
                let at = match (key, slider.at) {
                    ("down", None) => 0,
                    ("down", Some(at)) => at + 1,
                    (_, at) => at.unwrap_or_default().saturating_sub(1),
                };
                // Past the last shown, more of them show.
                if at >= slider.most && at < slider.list.pages.len() {
                    slider.most += d::MORE;
                }
                let at = at.min(slider.rows().count().saturating_sub(1));
                let is_any = slider.rows().next().is_some();
                slider.at = is_any.then_some(at);
                slider.scroll.scroll_to_item(slider.child_of(at));
                cx.notify();
            }
            "enter" => match slider.at {
                Some(at) => self.open_row(at, cx),
                None => return false,
            },
            "pagedown" => scrolled(&slider.scroll, page(&slider.scroll)),
            "pageup" => scrolled(&slider.scroll, -page(&slider.scroll)),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Escape lets go of what opened last.
    pub(super) fn timeline_escape(&mut self, cx: &mut Context<Self>) {
        match self.slider() {
            Some(slider) if slider.opened.is_some() => self.close_row(cx),
            _ => self.close_timeline(cx),
        }
    }
}

#[cfg(test)]
mod journey;
