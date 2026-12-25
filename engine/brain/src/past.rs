//! What Git remembers of the brain as a whole: which pages were worked on,
//! day by day, and what became of the pages that were in the inbox.
//!
//! A page that was moved is told under the name it has now, so what was done
//! to it before the move is its own.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use ahjo_core::Error;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

use crate::commits::git::{Repo, failed, fed, out};
use crate::page::Page;
use crate::pages::is_page;
use crate::policy::Policy;
use crate::writes::{bad, one};
use crate::{Brain, expiry, no_page};

/// A commit of more pages than this put the brain in another order: it says
/// nothing about any one of them.
const REORDERED: usize = 300;
/// How many commits that took pages out of the inbox are looked through.
const LOOKED_BACK: usize = 200;
/// The most days a span has.
const LONGEST: i32 = 40_000;

/// What was worked on, by day.
#[derive(Debug, Default, PartialEq)]
pub struct Worked {
    /// The oldest first: only the days with something, or every day of the
    /// span that was asked for.
    pub days: Vec<Day>,
    /// How many commits put the brain in another order, and are left out.
    pub reordered: usize,
}

#[derive(Debug, PartialEq)]
pub struct Day {
    /// Such as 2031-02-03: in UTC, or in the time zone that was asked for.
    pub day: String,
    /// The pages, by the paths they have now, each once.
    pub pages: Vec<String>,
    /// The pages whose last change that day deleted them. Told only of a
    /// span.
    pub gone: Vec<String>,
}

/// The days somebody asks about, both ends included.
#[derive(Clone, Copy, Debug)]
pub struct Days<'a> {
    /// The first day there was a commit when not said.
    pub from: Option<&'a str>,
    /// Today when not said.
    pub to: Option<&'a str>,
    /// The time zone whose days they are, such as Europe/Helsinki.
    pub zone: &'a str,
}

/// What came of the brain between the start of one day and the end of
/// another.
#[derive(Debug)]
pub struct Span {
    pub zone: String,
    pub from: String,
    pub to: String,
    /// By path.
    pub pages: Vec<Spanned>,
    /// The commits that touched `pages`, the newest first.
    pub commits: Vec<Commit>,
    /// How many commits put the brain in another order. They are none of
    /// `commits`, and what they did to a page still shows at the two ends.
    pub reordered: usize,
}

/// A page that was worked on in a span.
#[derive(Debug)]
pub struct Spanned {
    /// The path it has now, or had last.
    pub path: String,
    /// The page as the span began; none when it was not there yet.
    pub before: Option<Then>,
    /// The page as the span ended; none when it was gone by then.
    pub after: Option<Then>,
    /// The commits that touched it, the newest first.
    pub commits: Vec<String>,
}

/// A page as it was once.
#[derive(Debug)]
pub struct Then {
    pub path: String,
    pub text: String,
    pub title: String,
    pub origin: String,
}

#[derive(Clone, Debug)]
pub struct Commit {
    pub commit: String,
    /// When, such as 2031-02-03T04:05:06Z.
    pub time: String,
    /// Its day in the span's time zone.
    pub day: String,
    /// Whose Git made it.
    pub author: String,
    /// Who else it says it is by.
    pub co_authors: Vec<String>,
    pub message: String,
}

/// A page that was in the inbox and was given its place.
#[derive(Debug, PartialEq)]
pub struct Filed {
    /// Where it was.
    pub path: String,
    pub title: String,
    pub origin: String,
    /// When, such as 2031-02-03T04:05:06Z.
    pub time: String,
    /// Where it went: the page it became, or the pages that changed as it
    /// was taken out. None when it was only taken out.
    pub to: Vec<String>,
    /// Whether it became the one page in `to`.
    pub is_moved: bool,
}

/// A commit, and the pages it made or changed that are there now.
pub struct Recent {
    pub commit: String,
    /// When, such as 2031-02-03T04:05:06Z.
    pub time: String,
    pub author: String,
    pub message: String,
    /// By path.
    pub pages: Vec<Arc<Page>>,
}

/// A file that a commit touched.
enum Touched {
    Moved { from: String, to: String },
    Written(String),
    Gone(String),
}

/// A commit, and the files in the brain that it touched.
struct Change {
    commit: String,
    seconds: i64,
    author: String,
    co_authors: Vec<String>,
    message: String,
    touched: Vec<Touched>,
}

impl Brain {
    /// The pages that were worked on, day by day. Reads all that Git holds.
    pub fn worked(&self) -> Result<Worked, Error> {
        let Some(repo) = history_of(self)? else {
            return Ok(Worked::default());
        };
        // Every file, so that a page is found where it was before.
        Ok(by_day(&log(&repo, &["HEAD"])?))
    }

    /// Every day of `asked`, with the pages worked on and those deleted. The
    /// same pages as [`Brain::span`] tells of those days.
    pub fn worked_in(&self, asked: Days) -> Result<(String, Worked), Error> {
        let asked = Asked::read(asked)?;
        let zone = asked.name.clone();
        let Some(repo) = history_of(self)? else {
            let worked = Worked {
                days: asked.empty(None),
                reordered: 0,
            };
            return Ok((zone, worked));
        };
        let changes = asked.log(&repo)?;
        let followed = follow(&changes, &|change| asked.has(change.seconds));
        // The last thing that was done to a page on a day says what came of
        // it that day, and is met first.
        let mut days: BTreeMap<Date, BTreeMap<&str, bool>> = BTreeMap::new();
        for page in &followed.pages {
            for touch in page.touches.iter().filter(|touch| !touch.is_reordering) {
                let day = days.entry(asked.day(changes[touch.change].seconds));
                (day.or_default().entry(page.path)).or_insert(touch.after.is_none());
            }
        }
        let oldest = changes.last().map(|change| asked.day(change.seconds));
        let mut all = asked.empty(oldest);
        for day in &mut all {
            let touched = (day.day.parse().ok()).and_then(|day: Date| days.remove(&day));
            for (path, is_gone) in touched.unwrap_or_default() {
                match is_gone {
                    true => day.gone.push(path.to_owned()),
                    false => day.pages.push(path.to_owned()),
                }
            }
        }
        let worked = Worked {
            days: all,
            reordered: followed.reordered,
        };
        Ok((zone, worked))
    }

    /// The pages that were worked on in the days of `asked`, those deleted
    /// included, as they were at its two ends; only the page `name` when
    /// there is one.
    pub fn span(&self, asked: Days, name: Option<&str>) -> Result<Span, Error> {
        let asked = Asked::read(asked)?;
        let now = self.folder.now()?;
        let repo = history_of(self)?;
        let changes = match &repo {
            Some(repo) => asked.log(repo)?,
            None => Vec::new(),
        };
        let mut followed = follow(&changes, &|change| asked.has(change.seconds));
        (followed.pages).retain(|page| page.touches.iter().any(|touch| !touch.is_reordering));
        if let Some(name) = name {
            let path = match now.pages.meant(name).is_empty() {
                false => one(&now, name)?,
                true => name.trim().to_owned(),
            };
            let is_there = now.pages.at(&path).is_some();
            (followed.pages).retain(|page| {
                page.path == path || !is_there && page.touches.iter().any(|it| it.is_of(&path))
            });
            if followed.pages.is_empty() && !is_there {
                return Err(no_page(name));
            }
        }
        // The two ends of each: before its oldest touch, and after its newest.
        let ends = followed.pages.iter().flat_map(|page| {
            let (first, last) = (&page.touches[page.touches.len() - 1], &page.touches[0]);
            let commit = |touch: &Touch| changes[touch.change].commit.as_str();
            [
                Some((format!("{}^", commit(first)), first.before)),
                last.after.map(|path| (commit(last).to_owned(), path)),
            ]
        });
        let ends: Vec<Option<(String, &str)>> = ends.collect();
        let texts = match &repo {
            Some(repo) => {
                let asked: Vec<(String, &str)> = ends.iter().flatten().cloned().collect();
                texts(repo, &asked)?
            }
            None => Vec::new(),
        };
        let mut texts = texts.into_iter();
        let mut then = ends.iter().map(|end| {
            let (_, path) = end.as_ref()?;
            let text = texts.next().flatten()?;
            let page = Page::read(path, &text, &now.policy);
            Some(Then {
                path: (*path).to_owned(),
                text,
                title: page.title,
                origin: page.origin,
            })
        });
        let mut told: HashSet<usize> = HashSet::new();
        let mut pages: Vec<Spanned> = (followed.pages.iter())
            .map(|page| {
                let own = page.touches.iter().filter(|touch| !touch.is_reordering);
                let own: Vec<usize> = own.map(|touch| touch.change).collect();
                told.extend(&own);
                Spanned {
                    path: page.path.to_owned(),
                    before: then.next().flatten(),
                    after: then.next().flatten(),
                    commits: own.iter().map(|at| changes[*at].commit.clone()).collect(),
                }
            })
            .collect();
        pages.sort_by(|one, other| one.path.cmp(&other.path));
        let commits = (changes.iter().enumerate())
            .filter(|(at, _)| told.contains(at))
            .map(|(_, change)| Commit {
                commit: change.commit.clone(),
                time: time(change.seconds),
                day: asked.day(change.seconds).to_string(),
                author: change.author.clone(),
                co_authors: change.co_authors.clone(),
                message: change.message.clone(),
            })
            .collect();
        let oldest = changes.last().map(|change| asked.day(change.seconds));
        Ok(Span {
            from: asked.first(oldest).to_string(),
            to: asked.to.to_string(),
            zone: asked.name,
            pages,
            commits,
            reordered: followed.reordered,
        })
    }

    /// The last `most` commits that touched the brain, the newest first.
    pub fn recent(&self, most: usize) -> Result<Vec<Recent>, Error> {
        let now = self.folder.now()?;
        let Some(repo) = history_of(self)? else {
            return Ok(Vec::new());
        };
        let changes = log(&repo, &[&format!("-n{most}")])?;
        Ok((changes.into_iter())
            .map(|change| {
                let pages: BTreeMap<&str, &Arc<Page>> = (change.touched.iter())
                    .filter_map(|touched| match touched {
                        Touched::Moved { to, .. } | Touched::Written(to) => {
                            Some((to.as_str(), now.pages.at(to)?))
                        }
                        Touched::Gone(_) => None,
                    })
                    .collect();
                Recent {
                    pages: pages.into_values().cloned().collect(),
                    time: time(change.seconds),
                    commit: change.commit,
                    author: change.author,
                    message: change.message,
                }
            })
            .collect())
    }

    /// The pages that were given their place, the last one first.
    pub fn filed(&self) -> Result<Vec<Filed>, Error> {
        let now = self.folder.now()?;
        let (Some(inbox), Some(repo)) = (&now.policy.inbox, history_of(self)?) else {
            return Ok(Vec::new());
        };
        let said = out(repo
            .git()
            .args(["log", "--no-renames", "--diff-filter=D", "--format=%H"])
            .arg(format!("-n{LOOKED_BACK}"))
            .arg("--")
            .arg(format!("{}{inbox}", repo.prefix)))?;
        let commits = String::from_utf8_lossy(&said).into_owned();
        let commits: Vec<&str> = commits.lines().filter(|line| !line.is_empty()).collect();
        if commits.is_empty() {
            return Ok(Vec::new());
        }
        let asked = [&["--no-walk=unsorted"], commits.as_slice()].concat();
        let changes = log(&repo, &asked)?;
        let left: Vec<(&Change, &str)> = (changes.iter())
            .flat_map(|change| {
                (change.touched.iter()).filter_map(move |touched| match touched {
                    Touched::Moved { from, .. } | Touched::Gone(from) => Some((change, &**from)),
                    Touched::Written(_) => None,
                })
            })
            .filter(|(_, path)| now.policy.is_inbox(path) && is_page(path, &now.policy))
            .filter(|(_, path)| !path.contains('\n'))
            .collect();
        let asked = left.iter();
        let asked: Vec<(String, &str)> = asked
            .map(|(change, path)| (format!("{}^", change.commit), *path))
            .collect();
        let texts = texts(&repo, &asked)?;
        Ok((left.iter().zip(texts))
            .filter_map(|((change, path), text)| {
                let text = text.unwrap_or_default();
                let (to, is_moved) = went(change, path, &now.policy);
                // Moved within the inbox, it waits there still.
                if is_moved && to.iter().all(|to| now.policy.is_inbox(to)) {
                    return None;
                }
                let page = Page::read(path, &text, &now.policy);
                Some(Filed {
                    path: (*path).to_owned(),
                    title: page.title,
                    origin: page.origin,
                    time: time(change.seconds),
                    to,
                    is_moved,
                })
            })
            .collect())
    }
}

/// The days that [`Days`] names, once they are read.
struct Asked {
    from: Option<Date>,
    to: Date,
    zone: TimeZone,
    name: String,
}

impl Asked {
    fn read(asked: Days) -> Result<Asked, Error> {
        let zone = TimeZone::get(asked.zone).map_err(|_| {
            let message = format!(
                "{} is no time zone; say one such as Europe/Helsinki",
                asked.zone
            );
            bad(message)
        })?;
        let day = |day: &str| {
            let read = Some(day).filter(|day| expiry::is_date(day));
            (read.and_then(|day| day.parse::<Date>().ok()))
                .ok_or_else(|| bad(format!("{day} is no day; write one such as 2031-02-03")))
        };
        let from = asked.from.map(day).transpose()?;
        let to = match asked.to {
            Some(to) => day(to)?,
            None => Timestamp::now().to_zoned(zone.clone()).date(),
        };
        if let Some(from) = from {
            if from > to {
                return Err(bad(format!(
                    "the span ends on {to}, before it begins on {from}"
                )));
            }
            if (to - from).get_days() >= LONGEST {
                return Err(bad(format!("a span has at most {LONGEST} days")));
            }
        }
        Ok(Asked {
            from,
            to,
            name: zone.iana_name().unwrap_or(asked.zone).to_owned(),
            zone,
        })
    }

    fn day(&self, seconds: i64) -> Date {
        let time = Timestamp::from_second(seconds).unwrap_or_default();
        time.to_zoned(self.zone.clone()).date()
    }

    fn has(&self, seconds: i64) -> bool {
        let day = self.day(seconds);
        self.from.is_none_or(|from| from <= day) && day <= self.to
    }

    /// The span's first day, where the first commit was made on `oldest`.
    fn first(&self, oldest: Option<Date>) -> Date {
        let first = self.from.or(oldest).unwrap_or(self.to).min(self.to);
        // A commit may give any time as its own.
        first.max(self.to.saturating_sub((LONGEST - 1).days()))
    }

    /// Its days, with nothing on them yet.
    fn empty(&self, oldest: Option<Date>) -> Vec<Day> {
        (self.first(oldest).series(1.day()))
            .take_while(|day| *day <= self.to)
            .map(|day| Day {
                day: day.to_string(),
                pages: Vec::new(),
                gone: Vec::new(),
            })
            .collect()
    }

    /// The commits since the span began, also those after it: they say what
    /// its pages are called now.
    fn log(&self, repo: &Repo) -> Result<Vec<Change>, Error> {
        let since = self.from.and_then(|from| {
            let start = from.to_zoned(self.zone.clone()).ok()?;
            // Not --since, which stops at the first commit that is older,
            // though one with a later time may come after it.
            Some(format!(
                "--since-as-filter=@{}",
                start.timestamp().as_second() - 1
            ))
        });
        match &since {
            Some(since) => log(repo, &[since, "HEAD"]),
            None => log(repo, &["HEAD"]),
        }
    }
}

/// The repository the brain is in, when it holds a commit.
fn history_of(brain: &Brain) -> Result<Option<Repo>, Error> {
    let Some(repo) = Repo::of(&brain.folder.root)? else {
        return Ok(None);
    };
    Ok(repo.commit("HEAD")?.map(|_| repo))
}

/// A commit as `git log` is to say it, before the files it touched.
const FORMAT: &str = "--format=%x01%H%x00%ct%x00%an%x00\
    %(trailers:key=Co-Authored-By,valueonly,separator=%x02)%x00%s%x00";

/// The commits that `asked` names, the newest first, with what each touched
/// in the brain. A merge names no file of its own.
fn log(repo: &Repo, asked: &[&str]) -> Result<Vec<Change>, Error> {
    let said = out(repo
        .git()
        .args(["-c", "diff.renameLimit=20000", "log", "-z", "-M"])
        .args(["--name-status", FORMAT])
        .args(asked)
        .arg("--")
        .arg(match repo.prefix.is_empty() {
            true => ".",
            false => &repo.prefix,
        }))?;
    let mut changes = Vec::new();
    for change in said.split(|byte| *byte == 1).skip(1) {
        let mut parts = (change.split(|byte| *byte == 0)).map(|part| {
            String::from_utf8_lossy(part)
                .trim_start_matches('\n')
                .to_owned()
        });
        let mut next = || parts.next().unwrap_or_default();
        let commit = next();
        let seconds = next()
            .parse()
            .map_err(|_| failed(format!("git gave no time for the commit {commit}")))?;
        let (author, co_authors, message) = (next(), next(), next());
        // Each is a name and an address.
        let co_authors = (co_authors.split('\u{2}'))
            .map(|one| one.split('<').next().unwrap_or_default().trim().to_owned())
            .filter(|name| !name.is_empty());
        let mut parts = parts.filter(|part| !part.is_empty());
        let mut next = || parts.next().unwrap_or_default();
        let mut touched = Vec::new();
        while let Some(how) = Some(next()).filter(|how| !how.is_empty()) {
            let inside = |path: String| path.strip_prefix(&repo.prefix).map(str::to_owned);
            let first = inside(next());
            touched.extend(match how.as_bytes()[0] {
                b'R' => match (first, inside(next())) {
                    (Some(from), Some(to)) => Some(Touched::Moved { from, to }),
                    (from, to) => from.map(Touched::Gone).or(to.map(Touched::Written)),
                },
                b'C' => inside(next()).map(Touched::Written),
                b'D' => first.map(Touched::Gone),
                _ => first.map(Touched::Written),
            });
        }
        changes.push(Change {
            commit,
            seconds,
            author,
            co_authors: co_authors.collect(),
            message,
            touched,
        });
    }
    Ok(changes)
}

/// A page through the changes that touched it.
struct Followed<'a> {
    /// The path it has now, or had last.
    path: &'a str,
    /// The newest first, never empty.
    touches: Vec<Touch<'a>>,
}

struct Touch<'a> {
    /// Which of the changes.
    change: usize,
    /// Where the page is before it, if it is there then.
    before: &'a str,
    /// Where it is after it; none when it is deleted.
    after: Option<&'a str>,
    /// The change put the brain in another order.
    is_reordering: bool,
}

impl Touch<'_> {
    fn is_of(&self, path: &str) -> bool {
        self.before == path || self.after == Some(path)
    }
}

struct Trail<'a> {
    pages: Vec<Followed<'a>>,
    reordered: usize,
}

/// The pages that `changes`, the newest first, touched where `is_asked`,
/// each followed through its moves.
fn follow<'a>(changes: &'a [Change], is_asked: &dyn Fn(&Change) -> bool) -> Trail<'a> {
    let mut pages: Vec<Followed> = Vec::new();
    // Which page has a path, just after the change that is looked at.
    let mut at: HashMap<&str, usize> = HashMap::new();
    let mut reordered = 0;
    for (change_at, change) in changes.iter().enumerate() {
        let is_asked = is_asked(change);
        let mut touches: Vec<(usize, Touch)> = Vec::new();
        // All are found where they are after it, before any is put where it
        // was.
        for touched in &change.touched {
            let (before, after) = match touched {
                Touched::Moved { from, to } => (from.as_str(), Some(to.as_str())),
                Touched::Written(path) => (path.as_str(), Some(path.as_str())),
                Touched::Gone(path) => (path.as_str(), None),
            };
            let path = after.unwrap_or(before);
            let known = match touched {
                // Another page may have been there before it came.
                Touched::Moved { .. } => at.remove(path),
                _ => at.get(path).copied(),
            };
            let page = known.unwrap_or_else(|| {
                pages.push(Followed {
                    path,
                    touches: Vec::new(),
                });
                pages.len() - 1
            });
            let touch = Touch {
                change: change_at,
                before,
                after,
                is_reordering: false,
            };
            touches.push((page, touch));
        }
        for (page, touch) in &touches {
            at.insert(touch.before, *page);
        }
        touches.retain(|(page, _)| pages[*page].path.ends_with(".md"));
        let written = touches.iter().filter(|(_, touch)| touch.after.is_some());
        let is_reordering = written.count() > REORDERED;
        if is_asked {
            reordered += usize::from(is_reordering);
            for (page, touch) in touches {
                pages[page].touches.push(Touch {
                    is_reordering,
                    ..touch
                });
            }
        }
    }
    pages.retain(|page| !page.touches.is_empty());
    Trail { pages, reordered }
}

/// `changes`, the newest first, as days.
fn by_day(changes: &[Change]) -> Worked {
    let followed = follow(changes, &|_| true);
    let mut days: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for page in &followed.pages {
        for touch in &page.touches {
            if !touch.is_reordering && touch.after.is_some() {
                let day = time(changes[touch.change].seconds)[..10].to_owned();
                days.entry(day).or_default().push(page.path.to_owned());
            }
        }
    }
    let days = (days.into_iter()).map(|(day, mut pages)| {
        pages.sort();
        pages.dedup();
        Day {
            day,
            pages,
            gone: Vec::new(),
        }
    });
    Worked {
        days: days.collect(),
        reordered: followed.reordered,
    }
}

/// Where the page at `path` went in `change`, and whether it was moved there.
fn went(change: &Change, path: &str, policy: &Policy) -> (Vec<String>, bool) {
    let moved = (change.touched.iter()).find_map(|touched| match touched {
        Touched::Moved { from, to } if from == path => Some(to.clone()),
        _ => None,
    });
    if let Some(to) = moved {
        return (vec![to], true);
    }
    let pages = (change.touched.iter()).filter_map(|touched| match touched {
        Touched::Moved { to, .. } | Touched::Written(to) => Some(to),
        Touched::Gone(_) => None,
    });
    let pages = pages.filter(|to| is_page(to, policy) && !policy.is_inbox(to));
    (pages.cloned().collect(), false)
}

/// The texts of files, each a commit and a path in the brain; none for one
/// that Git does not hold.
fn texts(repo: &Repo, files: &[(String, &str)]) -> Result<Vec<Option<String>>, Error> {
    let mut asked = String::new();
    for (commit, path) in files {
        // Git is asked for each on a line of its own.
        asked.push_str(&match path.contains('\n') {
            true => format!("{}\n", repo.zero),
            false => format!("{commit}:{}{path}\n", repo.prefix),
        });
    }
    let mut git = repo.git();
    let said = fed(git.args(["cat-file", "--batch"]), asked.into_bytes())?;
    let mut rest = said.as_slice();
    let mut texts = Vec::new();
    for _ in files {
        let Some(end) = rest.iter().position(|byte| *byte == b'\n') else {
            return Err(failed("git cat-file ended before its last answer"));
        };
        let about = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 1..];
        // `<hash> blob <bytes>`, else why there is none.
        let words: Vec<&str> = about.rsplitn(3, ' ').collect();
        let size = match words.as_slice() {
            [size, "blob", _] => size.parse::<usize>().ok(),
            _ => None,
        };
        texts.push(match size.and_then(|size| rest.split_at_checked(size)) {
            Some((text, after)) => {
                rest = after.get(1..).unwrap_or_default();
                Some(String::from_utf8_lossy(text).into_owned())
            }
            None => None,
        });
    }
    Ok(texts)
}

fn time(seconds: i64) -> String {
    Timestamp::from_second(seconds)
        .unwrap_or_default()
        .to_string()
}
