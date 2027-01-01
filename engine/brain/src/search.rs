//! Finding pages by word. A page counts for the query's words it holds, where
//! it holds them, how many of them it has, and what its brain says such a
//! page weighs. A long page may also be found by the section that holds them.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::thread;

use regex::Regex;
use rusqlite::{Connection, OptionalExtension, Result};

use crate::expiry::today;
use crate::index::{Db, Tables, View, WordList, page_of, tables};
use crate::meaning::{Meaning, Near, NotReady, is_phrase, is_question, join, piece};
use crate::page::Page;
use crate::policy::{Lift, Policy, is_inside, retired_words};
use crate::relation::Relation;

/// Words that nearly every page holds, and say nothing of what is asked.
const STOP: &str = " a an and are as at be before but by can do does for from has have how i if in \
    into is it its my no not of on or our same so than that the their then there these they this \
    to was we what when where which while who why will with without you your ";
/// How many of the best matches are weighed.
const POOL: usize = 300;
/// The most words of a query that count, one bit each.
const MOST_WORDS: usize = 64;
/// A section is shorter than its page, so the same words score more in it.
const SECTION_WEIGHT: f64 = 0.45;
const LIMIT: usize = 12;
/// How many close matches a narrowed search names of those it left out.
const OUTSIDE: usize = 3;

/// What to find.
#[derive(Clone, Debug, Default)]
pub struct Search {
    pub words: String,
    pub kind: Option<String>,
    pub facet: Option<String>,
    /// Only pages that go by every one of these names: see [`Page::goes_by`].
    pub about: Vec<String>,
    /// Only pages in this folder at the top.
    pub collection: Option<String>,
    /// Pages that no longer hold, and no others.
    pub is_archive: bool,
    /// How many pages at most; 12 when not given.
    pub limit: Option<usize>,
}

/// The index does not hold every page yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Partial {
    pub done: usize,
    pub of: usize,
    /// It is being made again because it was damaged.
    pub was_damaged: bool,
}

#[derive(Debug, Default)]
pub struct Results {
    pub found: Vec<Found>,
    /// Retired words of the query, each with the term it is now, which was
    /// searched too.
    pub renamed: Renamed,
    /// Words that no page holds, in a large brain that has not read yet which
    /// words come near them.
    pub unmended: Vec<String>,
    pub partial: Option<Partial>,
    /// Why a search that goes by meaning went by its words alone, or by the
    /// meaning of some pages only.
    pub not_by_meaning: Option<NotReady>,
    /// How much was searched, where the search was narrowed by name.
    pub covered: Option<Covered>,
}

/// The pages that a narrowed search went through, of those that it would
/// have without the names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Covered {
    pub pages: usize,
    pub of: usize,
    /// The slugs of the closest matches among the others: a page on the
    /// subject may be filed elsewhere.
    pub outside: Vec<String>,
}

#[derive(Debug)]
pub struct Found {
    pub page: Arc<Page>,
    /// The section that matched best, where it did better than the page.
    pub section: Option<String>,
    /// Where the words are, each between » and «.
    pub excerpt: String,
    /// The page holds words of the query and may not be about it.
    pub is_weak: bool,
    /// The share of the query's words that the page holds as written.
    pub coverage: f64,
    /// The slugs of pages that say they replace it.
    pub superseded_by: Vec<String>,
}

/// Retired words, each with the term it is now.
type Renamed = Vec<(String, String)>;

/// One word of the query, as the index is asked for it.
struct Term {
    word: String,
    /// The phrases that are the word itself; none for a word the brain does
    /// not hold, which is then matched by what is near it.
    exact: Vec<String>,
    /// What to match.
    any: String,
}

/// A match, before what is shown of it is read.
struct Match {
    row: i64,
    page: Arc<Page>,
    is_section: bool,
    is_named: bool,
    is_weak: bool,
    /// It was found by what it means, and need not hold a word.
    is_meant: bool,
    /// The piece of it that means so; none for its beginning.
    piece: Option<usize>,
    coverage: f64,
    rank: f64,
}

/// The rows of one table that matched, best first.
struct Candidates {
    rows: Vec<(i64, f64, Arc<Page>)>,
    /// Which of the terms each row holds, a bit each.
    holds: HashMap<i64, u64>,
    /// In how many rows each term is.
    counts: Vec<usize>,
}

/// A lift of the policy that this query calls for.
struct Lifted<'a> {
    lift: &'a Lift,
    /// The terms that name the subject, a bit each.
    subject: u64,
}

impl View {
    pub fn search(
        &self,
        root: &Path,
        asked: &Search,
        meaning: Option<&Meaning>,
    ) -> Result<Results> {
        let policy = &*self.moment.policy;
        let names = tables(asked.is_archive);
        // A glossary that does not read is `check`'s to tell of.
        let retired = retired_words(root, &policy.glossaries).unwrap_or_default();
        let words = words(&asked.words);
        let (terms, renamed, unmended) =
            (self.db).read(|db| self.terms(db, names.pages, &words, &retired, asked.is_archive))?;
        let mut answer = Results {
            renamed,
            unmended,
            partial: self.partial.clone(),
            ..Results::default()
        };
        let day = today();
        let is_about = |page: &Page| asked.about.iter().all(|name| page.goes_by(name));
        let is_held = |page: &Page| {
            page.is_archived == asked.is_archive
                && (asked.is_archive || page.expires.as_ref().is_none_or(|until| *until >= day))
                && (asked.kind.as_ref()).is_none_or(|kind| *kind == page.kind)
                && (asked.facet.as_ref()).is_none_or(|facet| page.facets.contains(facet))
                && (asked.collection.as_ref()).is_none_or(|name| *name == page.collection)
        };
        let is_asked = |page: &Page| is_held(page) && is_about(page);
        if !asked.about.is_empty() {
            let mut covered = Covered::default();
            for page in self.moment.pages.iter().filter(|page| is_held(page)) {
                covered.of += 1;
                covered.pages += usize::from(is_about(page));
            }
            let everywhere = Search {
                about: Vec::new(),
                limit: None,
                ..asked.clone()
            };
            covered.outside = (self.search(root, &everywhere, meaning)?.found.iter())
                .filter(|found| !found.is_weak && !is_about(&found.page))
                .map(|found| found.page.slug.clone())
                .take(OUTSIDE)
                .collect();
            answer.covered = Some(covered);
        }
        if terms.is_empty() {
            return Ok(answer);
        }
        let lifted: Vec<Lifted> = (policy.lifts.iter())
            .map(|lift| Lifted {
                lift,
                subject: subject(lift, &asked.words, &terms),
            })
            .collect();

        let candidates = |is_section| {
            let table = match is_section {
                true => names.sections,
                false => names.pages,
            };
            let page = |row| {
                let page = self.pages.get(&page_of(row, is_section))?;
                is_asked(page).then(|| page.clone())
            };
            candidates(&self.db, table, &query(&terms, is_section), &terms, page)
        };
        let (pages, sections) = both(|| candidates(false), || candidates(true));
        let (pages, sections) = (pages?, sections?);
        // How rare a word is, is told by the pages alone.
        let counts = &pages.counts;
        let matches = |found: &Candidates, is_section| {
            let table = match is_section {
                true => names.sections,
                false => names.pages,
            };
            self.db.read(|db| {
                weigh(
                    db, table, found, is_section, &terms, counts, &lifted, policy,
                )
            })
        };
        let (pages, sections) = both(|| matches(&pages, false), || matches(&sections, true));

        let mut best: Vec<Match> = Vec::new();
        let mut places: HashMap<i64, usize> = HashMap::new();
        for found in pages?.into_iter().chain(sections?) {
            let id = page_of(found.row, found.is_section);
            match places.get(&id) {
                Some(at) if found.rank > best[*at].rank => best[*at] = found,
                Some(_) => {}
                None => {
                    places.insert(id, best.len());
                    best.push(found);
                }
            }
        }
        best.sort_by(|a, b| (b.is_named.cmp(&a.is_named)).then_with(|| b.rank.total_cmp(&a.rank)));
        // Who names a record wants that one.
        let is_named = best.iter().any(|found| found.is_named);
        // A few words that a page matches closely are looked for as they are;
        // where none does, what they mean may still name the page.
        let is_unmatched = best.first().is_none_or(|found| found.is_weak);
        if let Some(meaning) = meaning
            && !asked.is_archive
            && !is_named
            && (is_question(&asked.words) || is_unmatched && is_phrase(&asked.words))
        {
            let (near, why) = meaning.nearest(&asked.words, POOL, is_asked);
            answer.not_by_meaning = why;
            best.truncate(POOL);
            best = self.with_near(best, near, is_asked)?;
        }
        // A page named in full comes before pages that mention it more often.
        // Keep even short words here: "a" and "the" can be part of a name.
        let slug = tokens(&asked.words).join("-");
        if !is_named && let Some(at) = best.iter().position(|hit| hit.page.slug == slug) {
            best[at].is_weak = false;
            best[..=at].rotate_right(1);
        }
        best.truncate(asked.limit.unwrap_or(LIMIT));

        let replaced_by = |page: &Page| {
            let mut by: Vec<String> = Vec::new();
            for edge in self.moment.pages.edges_to(&page.slug) {
                if edge.relation == Relation::Supersedes && !by.contains(&edge.from.slug) {
                    by.push(edge.from.slug.clone());
                }
            }
            by
        };
        answer.found = self.db.read(|db| {
            (best.into_iter())
                .map(|found| {
                    if found.is_meant {
                        let (section, excerpt) = beginning(db, names, &found)?;
                        return Ok(Found {
                            excerpt,
                            section,
                            is_weak: found.is_weak,
                            coverage: found.coverage,
                            superseded_by: replaced_by(&found.page),
                            page: found.page,
                        });
                    }
                    let (table, name) = match found.is_section {
                        true => (names.sections, "name"),
                        false => (names.pages, "NULL"),
                    };
                    let shown = db
                        .prepare_cached(&format!(
                            "SELECT snippet({table}, 3, '»', '«', ' … ', 14), {name} \
                             FROM {table} WHERE {table} MATCH ? AND rowid = ?"
                        ))?
                        .query_row((query(&terms, found.is_section), found.row), |row| {
                            Ok((row.get::<_, String>(0)?, row.get(1)?))
                        });
                    let (excerpt, section) = match shown {
                        // Written again since it was found.
                        Err(rusqlite::Error::QueryReturnedNoRows) => Default::default(),
                        shown => shown?,
                    };
                    Ok(Found {
                        excerpt: excerpt.split_whitespace().collect::<Vec<_>>().join(" "),
                        section,
                        is_weak: found.is_weak,
                        coverage: found.coverage,
                        superseded_by: replaced_by(&found.page),
                        page: found.page,
                    })
                })
                .collect::<Result<_>>()
        })?;
        Ok(answer)
    }

    /// The pages found by word, joined with those near in meaning.
    fn with_near(
        &self,
        by_word: Vec<Match>,
        near: Vec<Near>,
        is_asked: impl Fn(&Page) -> bool,
    ) -> Result<Vec<Match>> {
        let near = self.db.read(|db| {
            let mut number = db.prepare_cached("SELECT id FROM item WHERE place = ?")?;
            let mut found = Vec::new();
            for one in near {
                let id: Option<i64> = number.query_row([&one.path], |row| row.get(0)).optional()?;
                // What is not indexed now is gone, or comes in a moment.
                if let Some((id, page)) = id.and_then(|id| Some((id, self.pages.get(&id)?)))
                    && is_asked(page)
                {
                    found.push(Match {
                        row: id,
                        page: page.clone(),
                        is_section: false,
                        is_named: false,
                        is_weak: true,
                        is_meant: true,
                        piece: one.piece,
                        coverage: 0.0,
                        rank: 0.0,
                    });
                }
            }
            Ok(found)
        })?;
        let numbers = |all: &[Match]| -> Vec<i64> {
            (all.iter().map(|one| page_of(one.row, one.is_section))).collect()
        };
        let is_weak = by_word.first().is_none_or(|best| best.is_weak);
        let order = join(&numbers(&by_word), &numbers(&near), is_weak);
        // What words found says more of why it is there.
        let mut all: HashMap<i64, Match> = (near.into_iter().chain(by_word))
            .map(|one| (page_of(one.row, one.is_section), one))
            .collect();
        Ok((order.iter().filter_map(|page| all.remove(page))).collect())
    }

    /// Each word as the index is asked for it, and the retired ones.
    fn terms(
        &self,
        db: &Connection,
        table: &str,
        words: &[String],
        retired: &BTreeMap<String, String>,
        is_archive: bool,
    ) -> Result<(Vec<Term>, Renamed, Vec<String>)> {
        let holds = |what: &str| {
            db.prepare_cached(&format!(
                "SELECT 1 FROM {table} WHERE {table} MATCH ? LIMIT 1"
            ))?
            .exists([what])
        };
        let (mut terms, mut renamed, mut unmended) = (Vec::new(), Vec::new(), Vec::new());
        let mut held = None;
        for word in words {
            let exact = format!("\"{word}\"");
            let mut term = Term {
                word: word.clone(),
                exact: Vec::new(),
                any: exact.clone(),
            };
            if holds(&exact)? {
                term.exact.push(exact);
            } else if holds(&format!("{exact}*"))? {
                // Still being typed.
                term.any = format!("{exact}*");
            } else {
                // Once for all of them, as it may wait.
                let held = match &held {
                    Some(held) => held,
                    None => held.insert(self.db.words(db, is_archive)?),
                };
                let near = match held {
                    Some(held) => near(word, held),
                    None => {
                        unmended.push(word.clone());
                        Vec::new()
                    }
                };
                if !near.is_empty() {
                    let near: Vec<String> = near.iter().map(|word| format!("\"{word}\"")).collect();
                    term.any = format!("({})", near.join(" OR "));
                }
            }
            let now = (retired.get(word))
                .or_else(|| retired.get(word.strip_suffix('s').filter(|one| !one.is_empty())?));
            if let Some(now) = now {
                let phrase = format!("\"{}\"", tokens(now).join(" "));
                if phrase != "\"\"" && holds(&phrase)? {
                    term.any = format!("({} OR {phrase})", term.any);
                    term.exact.push(phrase);
                    renamed.push((word.clone(), now.clone()));
                    unmended.retain(|one| one != word);
                }
            }
            terms.push(term);
        }
        Ok((terms, renamed, unmended))
    }
}

/// How the part of a page that the words asked are near to begins, after its own
/// heading, with the name of its section.
fn beginning(db: &Connection, names: Tables, found: &Match) -> Result<(Option<String>, String)> {
    let table = names.pages;
    let body: Option<String> = db
        .prepare_cached(&format!("SELECT body FROM {table} WHERE rowid = ?"))?
        .query_row([found.row], |row| row.get(0))
        .optional()?;
    let body = body.unwrap_or_default();
    let near = found.piece.and_then(|at| piece(&body, at));
    let section = near.and_then(|near| near.section);
    // The page's and the section's own names are told beside it.
    let heading = (near.map(|near| near.heading)).filter(|heading| {
        !heading.is_empty() && *heading != found.page.title && Some(*heading) != section
    });
    let text = near.map_or(&*body, |near| near.text);
    // Of the whole page, whose headings a piece no longer has.
    let said = (text.lines()).filter(|line| near.is_some() || !line.trim_start().starts_with('#'));
    let mut words = said.flat_map(str::split_whitespace);
    let mut excerpt = words.by_ref().take(20).collect::<Vec<_>>().join(" ");
    if words.next().is_some() {
        excerpt.push_str(" …");
    }
    if let Some(heading) = heading {
        excerpt = format!("{heading}: {excerpt}");
    }
    Ok((section.map(str::to_owned), excerpt))
}

/// Runs the two at once, each on a connection of its own.
fn both<T, U: Send>(
    one: impl FnOnce() -> Result<T>,
    other: impl FnOnce() -> Result<U> + Send,
) -> (Result<T>, Result<U>) {
    thread::scope(|scope| {
        let other = scope.spawn(other);
        let one = one();
        let other = other
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (one, other)
    })
}

fn tokens(text: &str) -> Vec<String> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").unwrap());
    (WORD.find_iter(&text.to_lowercase()))
        .map(|word| word.as_str().to_owned())
        .collect()
}

/// The words of a query that say something, each once; all of them when none
/// does.
fn words(text: &str) -> Vec<String> {
    let all: Vec<String> = (tokens(text).into_iter())
        .filter(|word| word.chars().nth(1).is_some())
        .collect();
    let is_stop = |word: &String| STOP.contains(&format!(" {word} "));
    let has_others = !all.iter().all(is_stop);
    let mut seen = HashSet::new();
    (all.into_iter())
        .filter(|word| !(has_others && is_stop(word)) && seen.insert(word.clone()))
        .take(MOST_WORDS)
        .collect()
}

/// What to match in a table. A section must hold a word in its own text: the
/// page's title and summary are in each of its rows.
fn query(terms: &[Term], is_section: bool) -> String {
    let any = (terms.iter().map(|term| term.any.as_str()))
        .collect::<Vec<_>>()
        .join(" OR ");
    match is_section {
        true => format!("({any}) AND body : ({any})"),
        false => any,
    }
}

/// The best matches, and which terms each holds. The two are read at once:
/// either goes through every match of a common word.
fn candidates(
    db: &Db,
    table: &str,
    query: &str,
    terms: &[Term],
    page: impl Fn(i64) -> Option<Arc<Page>>,
) -> Result<Candidates> {
    let best = || {
        db.read(|db| {
            let mut rows = Vec::new();
            let mut scored = db.prepare_cached(&format!(
                "SELECT rowid, -bm25({table}, 10, 8, 6, 1) AS score FROM {table} \
                 WHERE {table} MATCH ? ORDER BY score DESC"
            ))?;
            let mut scored = scored.query([query])?;
            while rows.len() < POOL
                && let Some(row) = scored.next()?
            {
                let id = row.get(0)?;
                if let Some(page) = page(id) {
                    rows.push((id, row.get(1)?, page));
                }
            }
            Ok(rows)
        })
    };
    let matching = || {
        db.read(|db| {
            let mut matching = db.prepare_cached(&format!(
                "SELECT rowid FROM {table} WHERE {table} MATCH ? ORDER BY rowid"
            ))?;
            (terms.iter())
                .map(|term| matching.query_map([&term.any], |row| row.get(0))?.collect())
                .collect::<Result<Vec<Vec<i64>>>>()
        })
    };
    let (rows, matching) = both(best, matching);
    let (rows, matching) = (rows?, matching?);
    let holds = (rows.iter())
        .map(|(row, ..)| {
            let held = (matching.iter().enumerate())
                .filter(|(_, rows)| rows.binary_search(row).is_ok())
                .fold(0, |held, (at, _)| held | 1 << at);
            (*row, held)
        })
        .collect();
    Ok(Candidates {
        rows,
        holds,
        counts: matching.iter().map(Vec::len).collect(),
    })
}

#[allow(clippy::too_many_arguments)]
fn weigh(
    db: &Connection,
    table: &str,
    found: &Candidates,
    is_section: bool,
    terms: &[Term],
    counts: &[usize],
    lifted: &[Lifted],
    policy: &Policy,
) -> Result<Vec<Match>> {
    let all = u64::MAX >> (MOST_WORDS - terms.len());
    let exact = bits(terms, |term| !term.exact.is_empty());
    let count = terms.len() as f64;
    let close = close(db, table, terms, counts, all, &found.holds)?;
    let close_on: Vec<HashSet<i64>> = (lifted.iter())
        .map(|lifted| match lifted.subject.count_ones() {
            0 | 1 => Ok(HashSet::new()),
            _ => self::close(db, table, terms, counts, lifted.subject, &found.holds),
        })
        .collect::<Result<_>>()?;
    Ok((found.rows.iter())
        .map(|(row, score, page)| {
            let held = found.holds.get(row).copied().unwrap_or_default();
            let coverage = f64::from((held & exact).count_ones()) / count;
            let mut share = f64::from(held.count_ones()) / count;
            let mut weight = policy.weight(&page.path, &page.kind);
            let mut is_strong = coverage >= 0.5 && close.contains(row);
            let mut is_named = false;
            for (lifted, close) in lifted.iter().zip(&close_on) {
                let Lifted { lift, subject } = lifted;
                if !is_inside(&page.path, &lift.folder) {
                    continue;
                }
                is_named |= lift.numbered
                    && (page.slug.rsplit('-').next())
                        .is_some_and(|last| terms.iter().any(|term| term.word == last))
                    && is_number(&page.slug);
                // What a question says of itself is no evidence: the record
                // must hold most of the words that name the subject.
                let (on, of) = ((held & exact & subject).count_ones(), subject.count_ones());
                if on >= 2 && on * 2 >= of {
                    weight = lift.weight;
                    share = f64::from(on) / f64::from(of);
                    is_strong |= close.contains(row);
                }
            }
            let part = if is_section { SECTION_WEIGHT } else { 1.0 };
            Match {
                row: *row,
                page: page.clone(),
                is_section,
                is_named,
                is_weak: !(is_named || is_strong),
                is_meant: false,
                piece: None,
                coverage,
                rank: score * weight * share * share * part,
            }
        })
        .collect())
}

/// Whether a slug ends in letters and a number, such as ab12.
fn is_number(slug: &str) -> bool {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|-)[a-z]+\d+$").unwrap());
    NUMBER.is_match(slug)
}

fn bits(terms: &[Term], is_in: impl Fn(&Term) -> bool) -> u64 {
    (terms.iter().enumerate())
        .filter(|(_, term)| is_in(term))
        .fold(0, |bits, (at, _)| bits | 1 << at)
}

/// The terms that name what a question is about, when `asked` is a question
/// this lift is for.
fn subject(lift: &Lift, asked: &str, terms: &[Term]) -> u64 {
    match lift.asks.as_ref().is_some_and(|asks| asks.is_match(asked)) {
        true => bits(terms, |term| !lift.besides.contains(&term.word)),
        false => 0,
    }
}

/// The rows of `among` that hold the rarest of the terms `which` together: a
/// long page that is about something else may hold them far apart. A word
/// alone must name the page, as one in its text is only a mention.
fn close(
    db: &Connection,
    table: &str,
    terms: &[Term],
    counts: &[usize],
    which: u64,
    among: &HashMap<i64, u64>,
) -> Result<HashSet<i64>> {
    let mut of: Vec<(usize, &Term)> = (terms.iter().enumerate())
        .filter(|(at, _)| which & (1 << at) != 0)
        // A word the brain does not hold is rarer than any.
        .map(|(at, term)| match term.exact.is_empty() {
            true => (0, term),
            false => (counts[at], term),
        })
        .collect();
    of.sort_by_key(|(count, _)| *count);
    let is_exact = |at: usize| of.get(at).is_some_and(|(_, term)| !term.exact.is_empty());
    let phrases = |at: usize| format!("({})", of[at].1.exact.join(" OR "));
    let near = |count: usize, apart: usize| {
        let mut ways = vec![String::new()];
        for (_, term) in &of[..count] {
            ways = (ways.iter())
                .flat_map(|way| {
                    term.exact
                        .iter()
                        .map(move |phrase| format!("{way} {phrase}"))
                })
                .collect();
        }
        (ways.iter())
            .map(|way| format!("NEAR({}, {apart})", way.trim_start()))
            .collect::<Vec<_>>()
            .join(" OR ")
    };
    let named = "{title aliases summary} :";
    let query = match of.len() {
        1 if is_exact(0) => format!("{named} {}", phrases(0)),
        0 | 1 => return Ok(HashSet::new()),
        _ if !is_exact(0) || !is_exact(1) => return Ok(HashSet::new()),
        many => {
            let apart = if many > 2 { 4 } else { 20 };
            let mut query = format!(
                "{} OR {named} ({} AND {})",
                near(2, apart),
                phrases(0),
                phrases(1)
            );
            if is_exact(2) {
                query.push_str(&format!(" OR {}", near(3, 20)));
            }
            query
        }
    };
    let mut matching =
        db.prepare_cached(&format!("SELECT rowid FROM {table} WHERE {table} MATCH ?"))?;
    let mut rows = matching.query([query])?;
    let mut close = HashSet::new();
    while let Some(row) = rows.next()? {
        let row = row.get(0)?;
        if among.contains_key(&row) {
            close.insert(row);
        }
    }
    Ok(close)
}

/// The brain's words within a small distance of `word`, whole or as the start
/// of a longer one: the closest three, and of those as close, the most used.
fn near(word: &str, held: &WordList) -> Vec<String> {
    let word: Vec<char> = word.chars().collect();
    let most = match word.len() {
        0..4 => return Vec::new(),
        4 => 1,
        _ => 2,
    };
    // Every letter of the word that a term lacks takes a change, which rules
    // out nearly all of them without working out the distance.
    let letters = |of: &[char]| {
        of.iter()
            .fold(0_u64, |all, one| all | 1 << (*one as u32 % 64))
    };
    let wanted = letters(&word);
    let mut rows = <[Vec<usize>; 3]>::default();
    let mut found: Vec<(usize, Reverse<u32>, &str)> = Vec::new();
    let mut term = Vec::new();
    for (text, pages) in held.iter() {
        term.clear();
        term.extend(text.chars());
        let start = &term[..term.len().min(word.len() + most)];
        if term.len() + most < word.len() || (wanted & !letters(start)).count_ones() as usize > most
        {
            continue;
        }
        let whole = match term.len().abs_diff(word.len()) <= most {
            true => distance(&word, &term, most, &mut rows),
            false => None,
        };
        let start = match term.len() > word.len() {
            true => distance(&word, &term[..word.len()], most, &mut rows),
            false => None,
        };
        if let Some(apart) = whole.into_iter().chain(start).min() {
            found.push((apart, Reverse(pages), text));
        }
    }
    found.sort();
    (found.iter().take(3))
        .map(|(_, _, word)| (*word).to_owned())
        .collect()
}

/// How many letters to add, drop, change or swap with the next to make one
/// word the other, up to `most`. The rows are room to work in: only the cells
/// within `most` of the diagonal can count, and `most + 1` stands for more.
fn distance(a: &[char], b: &[char], most: usize, rows: &mut [Vec<usize>; 3]) -> Option<usize> {
    let more = most + 1;
    if a.len().abs_diff(b.len()) > most {
        return None;
    }
    for row in rows.iter_mut() {
        row.clear();
        row.resize(b.len() + 2, more);
    }
    let [before, last, row] = rows;
    for (at, cell) in last.iter_mut().enumerate().take(more) {
        *cell = at;
    }
    for i in 1..=a.len() {
        let (from, to) = (i.saturating_sub(most).max(1), (i + most).min(b.len()));
        row[from - 1] = if from == 1 { i.min(more) } else { more };
        let mut least = row[from - 1];
        for j in from..=to {
            let mut cell = (last[j] + 1)
                .min(row[j - 1] + 1)
                .min(last[j - 1] + usize::from(a[i - 1] != b[j - 1]));
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cell = cell.min(before[j - 2] + 1);
            }
            row[j] = cell.min(more);
            least = least.min(row[j]);
        }
        row[to + 1] = more;
        if least > most {
            return None;
        }
        std::mem::swap(before, last);
        std::mem::swap(last, row);
    }
    Some(last[b.len()]).filter(|apart| *apart <= most)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_misspelt_word_is_near_the_one_meant() {
        let mut held = WordList::default();
        for (word, pages) in [("zephyrpick", 2), ("zephyr", 9), ("boat", 5), ("boots", 1)] {
            held.add(word, pages);
        }
        let near = |word| super::near(word, &held);
        assert_eq!(near("zephirpick"), ["zephyrpick"]);
        assert_eq!(near("zehpyrpic"), ["zephyrpick"]);
        assert_eq!(near("baot"), ["boat", "boots"]);
        assert_eq!(near("zephyx"), ["zephyr", "zephyrpick"]);
        assert!(near("bot").is_empty() && near("qqqqqqqq").is_empty());
    }

    #[test]
    fn a_distance_counts_each_change_once() {
        let apart = |a: &str, b: &str, most| {
            let [a, b] = [a, b].map(|word| word.chars().collect::<Vec<_>>());
            let one = distance(&a, &b, most, &mut Default::default());
            assert_eq!(one, distance(&b, &a, most, &mut Default::default()));
            one
        };
        for (a, b, expected) in [
            ("keel", "keel", Some(0)),
            ("keel", "kel", Some(1)),
            ("keel", "keels", Some(1)),
            ("keel", "heel", Some(1)),
            ("keel", "ekel", Some(1)),
            ("keel", "kele", Some(1)),
            ("sailing", "asilign", Some(2)),
            ("sailing", "sling", Some(2)),
            ("sailing", "ssailingg", Some(2)),
            ("sailing", "boilings", None),
            ("sailing", "sail", None),
            ("ab", "", Some(2)),
        ] {
            assert_eq!(apart(a, b, 2), expected, "{a} {b}");
        }
        assert_eq!(apart("keel", "ekle", 1), None);
    }

    #[test]
    fn a_query_is_its_words_that_say_something() {
        assert_eq!(words("What is the Keel's keel, a?"), ["keel"]);
        assert_eq!(words("what is it"), ["what", "is", "it"]);
        assert!(words("a ?").is_empty());
    }
}
