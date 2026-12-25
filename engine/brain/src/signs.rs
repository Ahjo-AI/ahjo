//! Signs that a page may be wrong, found with no judgement and no tokens: a
//! link to what is gone, and a link to a desk ask that the user has answered
//! again since the line was written. A page that says how it was, a record or
//! an archived one, has none, nor has one that nobody has placed yet.
//!
//! What a page's text says of itself is kept until its file changes, and so
//! is what Git says of its lines: asked again, only what changed is read.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::resume_unwind;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::thread;

use ahjo_core::Error;
use jiff::Timestamp;
use regex::Regex;

use crate::check::{gone, host_links};
use crate::commits::git::{Repo, git, out};
use crate::folder::Moment;
use crate::front::split;
use crate::links::{blanked, targets};
use crate::page::Page;
use crate::pages::{self, Stamp};
use crate::policy::Policy;
use crate::writes::version;
use crate::{Brain, one_line};

/// How many pages' lines Git is asked about at once.
const AT_ONCE: usize = 8;
/// How much of a line is shown, in characters.
const SHOWN: usize = 300;

/// The signs on a brain's pages.
#[derive(Clone, Debug, Default)]
pub struct Signs {
    /// By path and line.
    pub all: Vec<Sign>,
    /// The paths of pages that do not read just now, so that what they have
    /// is not known.
    pub unread: Vec<String>,
}

/// One sign, on one page.
#[derive(Clone, Debug)]
pub struct Sign {
    /// Stays the same while the paragraph it stands in and what it points at
    /// do, wherever the page is moved.
    pub id: String,
    pub page: Arc<Page>,
    pub kind: SignKind,
    /// The file or the page that the link is to.
    pub target: String,
    /// The line of the page's file, from 1.
    pub line: usize,
    /// That line, or the start of a long one.
    pub text: String,
    /// Why the page may be wrong, in a sentence or two.
    pub why: String,
    /// The day since which it may be: the newer answer's, or that of the line
    /// with a link to what is gone, as nobody recorded when that went. None
    /// where Git does not have the line.
    pub since: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignKind {
    /// A link to a file or a page that is not there.
    Gone,
    /// A link to a desk ask that was answered again after the line was
    /// written, on a page that does not tell of the last answer yet.
    NewerRound,
}

/// What was read of the pages, by their paths.
#[derive(Default)]
pub struct Cache {
    /// The policy it was read by.
    policy: Option<Arc<Policy>>,
    pages: HashMap<String, (Stamp, Arc<Read>)>,
}

/// What a page's text has that signs are found by.
#[derive(Default)]
struct Read {
    links: Vec<Link>,
    /// Of a desk ask's record: its rounds, each with the day it was answered.
    rounds: Vec<(u32, String)>,
    /// The day each line asked about was last changed.
    days: Mutex<HashMap<usize, String>>,
}

struct Link {
    /// The page's slug, or the target of a link to a file of this machine.
    to: String,
    is_file: bool,
    line: usize,
    text: String,
    /// The hash of the paragraph, the item or the row that it is in.
    around: String,
}

/// A link that is a sign, if the line is as old as that takes.
struct Lead<'a> {
    page: &'a Arc<Page>,
    read: &'a Arc<Read>,
    link: &'a Link,
    to: To,
}

enum To {
    File(String),
    Page,
    Ask(Arc<Page>, Arc<Read>),
}

impl Brain {
    pub fn signs(&self) -> Result<Signs, Error> {
        let now = self.folder.now()?;
        let read = self.read_for_signs(&now);
        let mut leads: Vec<Lead> = Vec::new();
        for page in now.pages.iter().filter(|page| is_held_to(page, &now)) {
            let Some(own) = read.get(page.path.as_str()) else {
                continue;
            };
            leads.extend(own.links.iter().filter_map(|link| {
                let to = leads_to(link, &now, &read)?;
                Some(Lead {
                    page,
                    read: own,
                    link,
                    to,
                })
            }));
        }
        self.date(&leads)?;
        let told = told_since(&leads);
        let is_told = |lead: &Lead| match &lead.to {
            To::Ask(ask, _) => told.contains(&(lead.page.path.as_str(), ask.path.as_str())),
            _ => false,
        };
        let leads = leads.iter().filter(|lead| !is_told(lead));
        let mut signs: Vec<Sign> = leads.filter_map(Lead::sign).collect();
        signs.sort_by(|one, other| {
            (&one.page.path, one.line, &one.target).cmp(&(
                &other.page.path,
                other.line,
                &other.target,
            ))
        });
        // The same link twice in a paragraph is one sign.
        let mut seen = HashSet::new();
        signs.retain(|sign| seen.insert(sign.id.clone()));
        let unread = now.pages.iter().filter(|page| !page.is_read());
        Ok(Signs {
            all: signs,
            unread: unread.map(|page| page.path.clone()).collect(),
        })
    }

    /// What Git on this computer calls its user, if it says.
    pub fn user(&self) -> Option<String> {
        let mut git = git(&self.folder.root);
        let name = out(git.args(["config", "user.name"])).ok()?;
        let name = one_line(&String::from_utf8_lossy(&name));
        (!name.is_empty()).then_some(name)
    }

    /// What the pages say that signs are found by, read where the file
    /// changed since the last time.
    fn read_for_signs(&self, now: &Moment) -> HashMap<String, Arc<Read>> {
        let mut cache = self.signs.lock().unwrap_or_else(PoisonError::into_inner);
        let is_same = (cache.policy.as_ref()).is_some_and(|it| Arc::ptr_eq(it, &now.policy));
        if !is_same {
            cache.pages.clear();
            cache.policy = Some(now.policy.clone());
        }
        let mut known = std::mem::take(&mut cache.pages);
        let mut all = HashMap::new();
        for page in now.pages.iter() {
            if !is_held_to(page, now) && !is_ask(page) {
                continue;
            }
            let stamp = now.files.read(&page.path).and_then(pages::Read::stamp);
            let held = known.remove(&page.path);
            let held = held.filter(|(was, _)| Some(*was) == stamp);
            let read = match held {
                Some((_, read)) => read,
                None => {
                    // One that is gone by now has no signs.
                    let Ok((_, bytes)) = pages::read(&self.folder.root.join(&page.path)) else {
                        continue;
                    };
                    let text = String::from_utf8_lossy(&bytes);
                    Arc::new(Read::of(page, &text, now))
                }
            };
            if let Some(stamp) = stamp {
                (cache.pages).insert(page.path.clone(), (stamp, read.clone()));
            }
            all.insert(page.path.clone(), read);
        }
        all
    }

    /// Finds out from Git when the lines of `leads` were last changed.
    fn date(&self, leads: &[Lead]) -> Result<(), Error> {
        let Some(repo) = Repo::of(&self.folder.root)? else {
            return Ok(());
        };
        let mut asked: BTreeMap<&str, (&Read, Vec<usize>)> = BTreeMap::new();
        for lead in leads.iter().filter(|lead| lead.day().is_none()) {
            let (_, lines) =
                (asked.entry(&lead.page.path)).or_insert_with(|| (lead.read, Vec::new()));
            if !lines.contains(&lead.link.line) {
                lines.push(lead.link.line);
            }
        }
        // Some pages have far more history than others: each lane takes the
        // next page when it is done with one.
        let lanes = AT_ONCE.min(asked.len());
        let asked = Mutex::new(asked.into_iter());
        let next = || asked.lock().unwrap_or_else(PoisonError::into_inner).next();
        let work = || {
            while let Some((path, (read, lines))) = next() {
                let found = days_of(&repo, path, &lines);
                let mut days = read.days.lock().unwrap_or_else(PoisonError::into_inner);
                days.extend(found);
            }
        };
        thread::scope(|scope| {
            let lanes: Vec<_> = (0..lanes).map(|_| scope.spawn(work)).collect();
            for lane in lanes {
                lane.join().unwrap_or_else(|panic| resume_unwind(panic));
            }
        });
        Ok(())
    }
}

/// Whether `page` is to say how things are now.
fn is_held_to(page: &Page, now: &Moment) -> bool {
    !page.is_archived
        && page.is_read()
        && !page.is_record(&now.policy)
        && !now.policy.is_inbox(&page.path)
}

fn is_ask(page: &Page) -> bool {
    page.origin == "desk" && page.is_read() && !page.is_archived
}

fn leads_to(link: &Link, now: &Moment, read: &HashMap<String, Arc<Read>>) -> Option<To> {
    if link.is_file {
        return gone(&link.to).map(To::File);
    }
    let slug = match now.pages.named(&link.to) {
        Ok(slug) => slug,
        Err(several) => return several.is_empty().then_some(To::Page),
    };
    let ask = now.pages.slug(&slug).filter(|page| is_ask(page))?;
    let own = read.get(&ask.path).filter(|own| own.rounds.len() > 1)?;
    Some(To::Ask(ask.clone(), own.clone()))
}

/// The pages, each with an ask, that link the ask on a line from after its
/// last answer: they tell of it already, whatever their older lines say.
fn told_since<'a>(leads: &'a [Lead]) -> HashSet<(&'a str, &'a str)> {
    (leads.iter())
        .filter_map(|lead| match &lead.to {
            To::Ask(ask, own) => {
                let is_told = lead.day()? >= own.rounds.first()?.1;
                is_told.then_some((lead.page.path.as_str(), ask.path.as_str()))
            }
            _ => None,
        })
        .collect()
}

impl Read {
    fn of(page: &Page, text: &str, now: &Moment) -> Read {
        let body = split(text).body;
        let mut read = Read::default();
        if is_ask(page) {
            read.rounds = rounds(body);
        }
        if !is_held_to(page, now) {
            return read;
        }
        let lines: Vec<&str> = body.lines().collect();
        let plain = blanked(body);
        for (at, line) in plain.lines().enumerate() {
            let files = host_links(line, &now.policy.host_links).into_iter();
            let is_lasting = |file: &String| {
                (now.policy.is_volatile.as_ref()).is_none_or(|volatile| !volatile.is_match(file))
            };
            let files = files.filter(is_lasting).map(|file| (file, true));
            let pages = targets(line, &page.path).into_iter();
            for (to, is_file) in files.chain(pages.map(|(slug, _)| (slug, false))) {
                let text = one_line(lines.get(at).unwrap_or(&""));
                read.links.push(Link {
                    to,
                    is_file,
                    line: page.front_lines + at + 1,
                    text: match text.char_indices().nth(SHOWN) {
                        Some((end, _)) => format!("{}\u{2026}", text[..end].trim_end()),
                        None => text,
                    },
                    around: version(around(&lines, at).join("\n").as_bytes()),
                });
            }
        }
        read
    }
}

/// The paragraph that line `at` is in: of a list its item, of a table its
/// row.
fn around<'a>(lines: &'a [&'a str], at: usize) -> &'a [&'a str] {
    static BEGINS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*(?:[-*+]\s|\d+[.)]\s|#{1,6}\s|\|)").unwrap());
    let is_blank = |line: &str| line.trim().is_empty();
    let from = (0..=at)
        .rev()
        .find(|&line| line == 0 || BEGINS.is_match(lines[line]) || is_blank(lines[line - 1]));
    let to =
        (at + 1..lines.len()).find(|&line| is_blank(lines[line]) || BEGINS.is_match(lines[line]));
    &lines[from.unwrap_or(at)..to.unwrap_or(lines.len())]
}

/// The rounds on the page of a desk ask (`engine/desk`, page.rs), each with
/// the day the user answered it.
fn rounds(body: &str) -> Vec<(u32, String)> {
    static ROUND: LazyLock<Regex> = LazyLock::new(|| {
        let asked = r"Asked [\d-]{10} by .+; answered (\d{4}-\d\d-\d\d)\.$";
        Regex::new(&format!(r"(?m)^## Round ([1-9]\d{{0,5}}): .*\n\n{asked}")).unwrap()
    });
    let all = ROUND.captures_iter(body);
    let mut found: Vec<(u32, String)> = Vec::new();
    for round in all.filter_map(|round| Some((round[1].parse().ok()?, round[2].to_owned()))) {
        // The last one comes first. What does not go on from there is text
        // that an agent wrote into its question.
        if found.last().is_none_or(|(last, _)| round.0 < *last) {
            found.push(round);
        }
    }
    found
}

/// The day that each of `lines` of the page at `path` was last changed. A
/// line that is not committed as it is has none, and neither has any where
/// Git cannot say.
fn days_of(repo: &Repo, path: &str, lines: &[usize]) -> HashMap<usize, String> {
    let mut git = repo.git();
    git.args(["blame", "--porcelain", "-w"]);
    git.args(lines.iter().map(|line| format!("-L{line},{line}")));
    let Ok(said) = out(git.arg("--").arg(format!("{}{path}", repo.prefix))) else {
        return HashMap::new();
    };
    let said = String::from_utf8_lossy(&said);
    let mut days: HashMap<&str, String> = HashMap::new();
    let mut found = HashMap::new();
    let (mut commit, mut line) = ("", 0);
    for said in said.lines() {
        // The line's own text comes last, after a tab.
        if said.starts_with('\t') {
            if let Some(day) = days.get(commit).filter(|_| commit != repo.zero) {
                found.insert(line, day.clone());
            }
            (commit, line) = ("", 0);
        } else if commit.is_empty() {
            let mut words = said.split(' ');
            commit = words.next().unwrap_or_default();
            line = (words.nth(1)).and_then(|at| at.parse().ok()).unwrap_or(0);
        } else if let Some(time) = said.strip_prefix("author-time ") {
            let time = time
                .parse()
                .ok()
                .and_then(|at| Timestamp::from_second(at).ok());
            days.extend(time.map(|time| (commit, time.to_string()[..10].to_owned())));
        }
    }
    found
}

impl Lead<'_> {
    /// The day its line was last changed.
    fn day(&self) -> Option<String> {
        let days = self
            .read
            .days
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        days.get(&self.link.line).cloned()
    }

    fn sign(&self) -> Option<Sign> {
        let day = self.day();
        let from = |day: &Option<String>| {
            (day.as_ref()).map_or_else(String::new, |day| format!(" The line is from {day}."))
        };
        let (kind, target, state, why, since) = match &self.to {
            To::File(file) => {
                let why = format!(
                    "It links the file {file}, which is not there.{}",
                    from(&day)
                );
                (SignKind::Gone, file.clone(), String::new(), why, day)
            }
            To::Page => {
                let to = self.link.to.clone();
                let why = format!("It links the page {to}, which is not there.{}", from(&day));
                (SignKind::Gone, to, String::new(), why, day)
            }
            To::Ask(ask, own) => {
                let written = day?;
                let (number, last) = own.rounds.first()?;
                // One written on the day of an answer may have known it.
                let first = (own.rounds.iter().rev()).find(|(_, day)| *day > written)?;
                let is_older = own.rounds.iter().any(|(_, day)| *day <= written);
                if !is_older {
                    return None;
                }
                let why = format!(
                    "It links the ask \"{}\", which was answered again after this was written on \
                     {written}: round {number} on {last}.",
                    ask.title
                );
                let (target, since) = (ask.slug.clone(), Some(first.1.clone()));
                (SignKind::NewerRound, target, number.to_string(), why, since)
            }
        };
        let own = [&self.page.slug, &target, &state, &self.link.around].map(String::as_str);
        Some(Sign {
            id: version(own.join("\n").as_bytes()),
            page: self.page.clone(),
            kind,
            target,
            line: self.link.line,
            text: self.link.text.clone(),
            why,
            since,
        })
    }
}
