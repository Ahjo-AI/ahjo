//! The words that a span changed, chosen and cut for somebody who reads them
//! all: what its pages no longer say, and what they say since. Only a page's
//! summary and body count. Words that went from one page to another changed
//! nothing, and neither did those that came and went within the span.

use std::collections::{HashMap, HashSet};
use std::panic::resume_unwind;
use std::sync::Arc;
use std::thread;

use ahjo_core::{Error, markdown};

use crate::page::Page;
use crate::past::{Span, Spanned, Then};
use crate::policy::{Policy, top};
use crate::quote::{NotSaid, has, plain, says};
use crate::{Brain, front, pages};

/// A page that is told of at all has room for this many bytes.
const FEWEST: usize = 600;
/// The most of a page's title that is given.
const TITLE: usize = 120;
/// What whoever gives the words may write around those of one page.
const AROUND: usize = 80;
/// How many threads read the pages that the span did not touch.
const AT_ONCE: usize = 4;
/// The origin of a page that Ahjo Desk wrote.
const DESK: &str = "desk";
/// A paragraph up to this long is given whole when a sentence of it changed.
const SHORT: usize = 300;
/// What stands where words were left out.
const GAP: &str = "\u{2026}";

/// What a span changed in the words of its pages.
#[derive(Debug, Default)]
pub struct ChangedWords {
    /// Those with room, the ones that lost words first.
    pub pages: Vec<ChangedPage>,
    /// The paths of those that there was no room for.
    pub left_out: Vec<String>,
    /// The pages that Ahjo Desk wrote. They are not read.
    pub desk_records: usize,
    /// Those that wait in the inbox. They are not read.
    pub inbox: usize,
    /// Those whose words are what they were, such as one only moved.
    pub unchanged: usize,
    /// The sentences that the pages of the span say when it ends, and those
    /// they lost that another page says, as they read.
    said: HashSet<String>,
}

#[derive(Debug)]
pub struct ChangedPage {
    /// Which of the span's pages.
    pub at: usize,
    /// Its title, or the start of a long one.
    pub title: String,
    /// What it no longer says, a paragraph or an item a line, under its
    /// headings.
    pub gone: String,
    /// What of `gone` still stands: on this page, or whole on another.
    pub still: String,
    /// What it says since.
    pub came: String,
    /// There was no room for all of it.
    pub is_cut: bool,
}

impl Brain {
    /// What `span` changed in the words of its pages, in at most `most`
    /// bytes, with [`AROUND`] of each page for its caller.
    pub fn changed_words(&self, span: &Span, most: usize) -> Result<ChangedWords, Error> {
        let now = self.folder.now()?;
        let touched: HashSet<&str> = (span.pages.iter())
            .flat_map(|page| {
                let ends = [&page.before, &page.after].into_iter().flatten();
                ends.map(|then| then.path.as_str())
                    .chain([page.path.as_str()])
            })
            .collect();
        // What the span did not touch is read as it is now. That is what it
        // was at the span's end, unless somebody wrote it since.
        let others: Vec<&Arc<Page>> = (now.pages.iter())
            .filter(|page| !touched.contains(page.path.as_str()))
            .filter(|page| !page.is_archived && !now.policy.is_inbox(&page.path))
            .filter(|page| page.origin != DESK)
            .filter(|page| (page.expires.as_ref()).is_none_or(|day| *day >= span.to))
            .collect();
        let elsewhere = |sought: &HashSet<String>| {
            let read = |page: &Arc<Page>| {
                let (_, bytes) = pages::read(&self.folder.root.join(&page.path)).ok()?;
                let then = Then {
                    path: page.path.clone(),
                    text: String::from_utf8(bytes).ok()?,
                    title: page.title.clone(),
                    origin: page.origin.clone(),
                };
                let sentences = blocks(&then, &now.policy).into_iter();
                let keys = sentences.flat_map(|it| it.sentences).map(|it| it.key);
                Some(keys.filter(|key| sought.contains(key)).collect::<Vec<_>>())
            };
            let read = &read;
            let share = others.len().div_ceil(AT_ONCE).max(1);
            thread::scope(|scope| {
                let shares: Vec<_> = (others.chunks(share))
                    .map(|share| {
                        scope.spawn(move || {
                            share
                                .iter()
                                .filter_map(|it| read(it))
                                .flatten()
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                (shares.into_iter())
                    .flat_map(|share| share.join().unwrap_or_else(|panic| resume_unwind(panic)))
                    .collect()
            })
        };
        Ok(changed(span, &now.policy, most, &elsewhere))
    }

    /// Whether there is a page at `path` now.
    pub fn has_page(&self, path: &str) -> Result<bool, Error> {
        Ok(self.folder.now()?.pages.at(path).is_some())
    }

    /// Whether the page `then` said `quote` and held on `day`.
    pub fn said_then(
        &self,
        then: &Then,
        quote: &str,
        day: &str,
    ) -> Result<Result<(), NotSaid>, Error> {
        let policy = &self.folder.now()?.policy;
        let page = Page::read(&then.path, &then.text, policy);
        let is_past = page.is_archived || page.expires.is_some_and(|until| *until < *day);
        Ok(if policy.is_inbox(&then.path) {
            Err(NotSaid::Unplaced)
        } else if is_past {
            Err(NotSaid::Past)
        } else {
            says(&then.text, quote, day)
        })
    }
}

impl ChangedWords {
    /// Whether a page says all of `quote` when the span ends, sentence by
    /// sentence.
    pub fn still_says(&self, quote: &str) -> bool {
        sentences(quote)
            .iter()
            .all(|it| self.said.contains(&it.key))
    }
}

impl Then {
    /// Whether the words `quote` are anywhere on it.
    pub fn has(&self, quote: &str) -> bool {
        has(&plain(&self.text), &plain(quote))
    }
}

/// The words of one page at the two ends of a span.
struct Ends {
    at: usize,
    was: Vec<Block>,
    is: Vec<Block>,
}

/// What `span` changed. `elsewhere` finds which sentences the pages say that
/// the span did not touch.
fn changed(
    span: &Span,
    policy: &Policy,
    most: usize,
    elsewhere: &dyn Fn(&HashSet<String>) -> HashSet<String>,
) -> ChangedWords {
    let mut words = ChangedWords::default();
    // Nobody has taken in what is in the inbox: it was not known before.
    let placed = |then: &Option<Then>| {
        let then = then.as_ref().filter(|then| !policy.is_inbox(&then.path));
        then.map(|then| blocks(then, policy)).unwrap_or_default()
    };
    let mut read: Vec<Ends> = Vec::new();
    for (at, page) in span.pages.iter().enumerate() {
        let Some(last) = page.after.as_ref().or(page.before.as_ref()) else {
            // It came and went.
            words.unchanged += 1;
            continue;
        };
        if last.origin == DESK {
            words.desk_records += 1;
        } else if policy.is_inbox(&last.path) {
            words.inbox += 1;
        } else {
            read.push(Ends {
                at,
                was: placed(&page.before),
                is: placed(&page.after),
            });
        }
    }
    let all = |of: fn(&Ends) -> &Vec<Block>| -> HashSet<String> {
        let blocks = read.iter().flat_map(of);
        let sentences = blocks.flat_map(|block| &block.sentences);
        sentences.map(|sentence| sentence.key.clone()).collect()
    };
    let (before, mut after) = (all(|page| &page.was), all(|page| &page.is));
    let lost: HashSet<String> = before.difference(&after).cloned().collect();
    if !lost.is_empty() {
        after.extend(elsewhere(&lost));
    }
    let mut found: Vec<Lines> = Vec::new();
    for Ends { at, was, is } in &read {
        let page = &span.pages[*at];
        let is_archived = (page.after.as_ref()).is_some_and(|it| top(&it.path) == policy.archive);
        let gone = lines(was, &after);
        // What is written in the archive is not what is known now.
        let came = match is_archived {
            true => Vec::new(),
            false => lines(is, &before),
        };
        match gone.is_empty() && came.is_empty() {
            true => words.unchanged += 1,
            false => {
                let last = page.after.as_ref().or(page.before.as_ref());
                let mut title = last.map(|then| then.title.clone()).unwrap_or_default();
                if title.len() > TITLE {
                    title.truncate(title.floor_char_boundary(TITLE - GAP.len()));
                    title.push_str(GAP);
                }
                let still = still(&gone.join("\n"), page.after.as_ref(), &after);
                found.push(Lines {
                    at: *at,
                    title,
                    gone,
                    still: still.len(),
                    came,
                });
            }
        }
    }
    let newest: HashMap<&str, usize> = (span.commits.iter().enumerate())
        .map(|(at, commit)| (commit.commit.as_str(), at))
        .collect();
    found.sort_by_cached_key(|lines| {
        let page = &span.pages[lines.at];
        let commit = page.commits.first();
        let since = commit.and_then(|commit| newest.get(commit.as_str()));
        (
            lines.gone.is_empty(),
            is_record(page, policy),
            since.copied().unwrap_or(usize::MAX),
        )
    });
    let mut room = most;
    found.retain(|lines| {
        let least = lines.size().min(FEWEST);
        let fits = least <= room;
        match fits {
            true => room -= least,
            false => words.left_out.push(span.pages[lines.at].path.clone()),
        }
        fits
    });
    let share = share(found.iter().map(Lines::size).collect(), most);
    let within = |lines: Lines| {
        let page = span.pages[lines.at].after.as_ref();
        lines.within(share, &|gone| still(gone, page, &after))
    };
    words.pages = found.into_iter().map(within).collect();
    words.said = after;
    words
}

fn is_record(page: &Spanned, policy: &Policy) -> bool {
    let last = page.after.as_ref().or(page.before.as_ref());
    last.is_some_and(|then| Page::read(&then.path, &then.text, policy).is_record(policy))
}

/// The most that each of `sizes` may have, so that all have at most `most`
/// together and what the small ones leave goes to the others.
fn share(mut sizes: Vec<usize>, most: usize) -> usize {
    sizes.sort_unstable();
    let (count, mut left) = (sizes.len(), most);
    for (at, size) in sizes.into_iter().enumerate() {
        let each = left / (count - at);
        if size > each {
            return each;
        }
        left -= size;
    }
    usize::MAX
}

/// The lines of one page that tell what changed.
struct Lines {
    at: usize,
    title: String,
    gone: Vec<String>,
    /// How long that is which still stands of all that is gone.
    still: usize,
    came: Vec<String>,
}

fn size(lines: &[String]) -> usize {
    lines.iter().map(|line| line.len() + 1).sum()
}

impl Lines {
    fn size(&self) -> usize {
        AROUND + self.title.len() + size(&self.gone) + self.still + size(&self.came)
    }

    /// In at most `most` bytes, of which neither side takes what the other
    /// needs of its half. `still` says what of a text still stands.
    fn within(self, most: usize, still: &dyn Fn(&str) -> String) -> ChangedPage {
        let is_cut = self.size() > most;
        let room = most.saturating_sub(AROUND + self.title.len());
        let (gone, came) = (size(&self.gone) + self.still, size(&self.came));
        let half = room / 2;
        let (gone, came) = match is_cut {
            false => (gone, came),
            true if gone <= half => (gone, room - gone),
            true if came <= half => (room - came, came),
            true => (half, half),
        };
        let mut text = first(&self.gone, gone);
        let mut stands = still(&text);
        if text.len() + stands.len() > gone {
            // What still stands of a text is no longer than the text.
            text = first(&self.gone, gone / 2);
            stands = still(&text);
        }
        ChangedPage {
            at: self.at,
            title: self.title,
            gone: text,
            still: stands,
            came: first(&self.came, came),
            is_cut,
        }
    }
}

/// The clauses of `gone` that the page still has, and the sentences of it that
/// any page has.
fn still(gone: &str, page: Option<&Then>, said: &HashSet<String>) -> String {
    let text = page.map_or_else(String::new, |then| plain(front::split(&then.text).body));
    let mut still = String::new();
    for sentence in gone
        .lines()
        .filter(|it| !it.starts_with('#'))
        .flat_map(sentences)
    {
        if said.contains(&sentence.key) {
            still.push_str(&format!("{}\n", sentence.text));
            continue;
        }
        let mut clauses = vec![unlisted(&sentence.text)];
        for mark in ["; ", ", ", ": ", " and ", " but "] {
            clauses = clauses.iter().flat_map(|it| it.split(mark)).collect();
        }
        for clause in clauses {
            let key = plain(clause);
            let key = key.trim_end_matches(['.', '!', '?', ',', ';', ':']);
            let letters = key.chars().filter(|it| it.is_alphanumeric()).count();
            if letters >= 12 && has(&text, key) {
                still.push_str(&format!("{}\n", clause.trim_end_matches('.')));
            }
        }
    }
    still
}

/// The first of `lines`, in at most `most` bytes.
fn first(lines: &[String], most: usize) -> String {
    let mut text = String::new();
    for line in lines {
        let room = most.saturating_sub(text.len());
        if line.len() < room {
            text.push_str(line);
            text.push('\n');
            continue;
        }
        let Some(room) = room.checked_sub(GAP.len() + 1) else {
            break;
        };
        let end = line.floor_char_boundary(room);
        let end = line[..end].rfind(' ').unwrap_or(0);
        text.push_str(&format!("{}{GAP}\n", &line[..end]));
        break;
    }
    text
}

/// A paragraph, an item, a row or a heading.
#[derive(Debug, Default)]
struct Block {
    /// The headings it is under and has not itself, outermost first.
    headings: Vec<String>,
    is_heading: bool,
    sentences: Vec<Sentence>,
}

#[derive(Debug)]
struct Sentence {
    text: String,
    /// What it reads as, however it is marked and broken into lines, and
    /// without the point it ends with, which who quotes it may leave out.
    key: String,
}

/// What of `blocks` has a sentence that is not in `others`, each under the
/// headings it is under.
fn lines(blocks: &[Block], others: &HashSet<String>) -> Vec<String> {
    let mut lines = Vec::new();
    let mut under: Vec<String> = Vec::new();
    for block in blocks {
        let is_told = |sentence: &Sentence| !others.contains(&sentence.key);
        if !block.sentences.iter().any(is_told) {
            continue;
        }
        let same = (under.iter().zip(&block.headings)).take_while(|(one, other)| one == other);
        lines.extend(block.headings[same.count()..].iter().cloned());
        under.clone_from(&block.headings);
        let whole: usize = block.sentences.iter().map(|it| it.text.len() + 1).sum();
        let mut line = String::new();
        let mut has_gap = false;
        for sentence in &block.sentences {
            if whole > SHORT && !is_told(sentence) {
                has_gap = true;
                continue;
            }
            if !line.is_empty() {
                line.push(' ');
            }
            if std::mem::take(&mut has_gap) {
                line.push_str(&format!("{GAP} "));
            }
            line.push_str(&sentence.text);
        }
        if block.is_heading {
            under.push(line.clone());
        }
        lines.push(line);
    }
    lines
}

/// The summary of `then` and its body, in blocks.
fn blocks(then: &Then, policy: &Policy) -> Vec<Block> {
    let page = Page::read(&then.path, &then.text, policy);
    let mut blocks = vec![Block {
        sentences: sentences(&page.summary),
        ..Block::default()
    }];
    // The headings so far, each with its depth.
    let mut under: Vec<(usize, String)> = Vec::new();
    let mut open = String::new();
    let mut is_code = false;
    let close = |open: &mut String, under: &[(usize, String)], blocks: &mut Vec<Block>| {
        blocks.push(Block {
            headings: under.iter().map(|(_, heading)| heading.clone()).collect(),
            is_heading: false,
            sentences: sentences(&std::mem::take(open)),
        });
    };
    for line in front::split(&then.text).body.lines() {
        let line = line.trim();
        let is_fence = line.starts_with("```") || line.starts_with("~~~");
        is_code ^= is_fence;
        let depth = line.len() - line.trim_start_matches('#').len();
        let is_heading = !is_code && depth > 0 && line[depth..].starts_with(' ');
        let is_item = line.starts_with('|') || unlisted(line) != line;
        if is_code || is_fence || is_heading || is_item || line.is_empty() {
            close(&mut open, &under, &mut blocks);
        }
        if is_fence || line.starts_with("<!--") && line.ends_with("-->") {
            continue;
        }
        // Whoever reads the lines is told the page's title with them.
        if is_heading && markdown::plain(line[depth..].trim()) == page.title {
            continue;
        }
        if is_heading {
            under.retain(|(other, _)| *other < depth);
            blocks.push(Block {
                headings: under.iter().map(|(_, heading)| heading.clone()).collect(),
                is_heading,
                sentences: vec![sentence(line)],
            });
            under.push((depth, line.to_owned()));
            continue;
        }
        if !open.is_empty() {
            open.push(' ');
        }
        open.push_str(line);
    }
    close(&mut open, &under, &mut blocks);
    blocks.retain(|block| !block.sentences.is_empty());
    blocks
}

/// `line` without the mark that makes it an item of a list.
fn unlisted(line: &str) -> &str {
    let numbered = line.trim_start_matches(|letter: char| letter.is_ascii_digit());
    let rest = match numbered.len() < line.len() {
        true => numbered.strip_prefix(". ").or(numbered.strip_prefix(") ")),
        false => (["- ", "* ", "+ "].iter()).find_map(|mark| line.strip_prefix(mark)),
    };
    rest.unwrap_or(line)
}

/// What a sentence ends with.
const ENDS: &[char] = &['.', '!', '?'];

fn sentence(text: &str) -> Sentence {
    Sentence {
        key: plain(unlisted(text)).trim_end_matches(ENDS).to_owned(),
        text: text.to_owned(),
    }
}

/// `text` in sentences. One cut too many, as after "e.g.", does no harm:
/// what stands together is given together.
fn sentences(text: &str) -> Vec<Sentence> {
    let text = text.trim();
    let mut all = Vec::new();
    let mut from = 0;
    for (at, _) in text.match_indices(' ') {
        let word = text[from..at].trim_end_matches(['"', '\'', ')', '*', '_', '\u{201d}']);
        let next = text[at + 1..].chars().next();
        // The number of an item is no sentence.
        let is_whole = word.ends_with(['.', '!', '?']) && !unlisted(&text[from..=at]).is_empty();
        if is_whole && next.is_some_and(|next| !next.is_lowercase()) {
            all.push(sentence(&text[from..at]));
            from = at + 1;
        }
    }
    all.push(sentence(&text[from..]));
    // A line of marks says nothing.
    all.retain(|sentence| sentence.key.chars().any(char::is_alphanumeric));
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::past::Commit;

    fn then(path: &str, body: &str) -> Then {
        Then {
            path: path.into(),
            text: format!("---\nsummary: \"\"\nupdated: 2031-01-01\n---\n{body}"),
            title: path.into(),
            origin: String::new(),
        }
    }

    /// A span whose pages are each a path with its body before and after.
    fn span(pages: &[(&str, Option<&str>, Option<&str>)]) -> Span {
        let pages = pages
            .iter()
            .enumerate()
            .map(|(at, (path, before, after))| Spanned {
                path: (*path).into(),
                before: before.map(|body| then(path, body)),
                after: after.map(|body| then(path, body)),
                commits: vec![at.to_string()],
            });
        let pages: Vec<Spanned> = pages.collect();
        let commits = (0..pages.len()).map(|at| Commit {
            commit: at.to_string(),
            time: String::new(),
            day: String::new(),
            author: String::new(),
            co_authors: Vec::new(),
            message: String::new(),
        });
        Span {
            zone: "UTC".into(),
            from: "2031-02-01".into(),
            to: "2031-02-28".into(),
            commits: commits.collect(),
            pages,
            reordered: 0,
        }
    }

    fn read(span: &Span, most: usize) -> ChangedWords {
        changed(span, &Policy::default(), most, &|_| HashSet::new())
    }

    #[test]
    fn only_what_reads_otherwise_is_a_change() {
        let was = "# Wood\n\n## Oak\n\nOak costs 40 euros. It is\ndry.\n\n- Teak is out.\n- Pine is in.\n";
        let is = "# Wood\n\n## Oak\n\nOak costs 45 euros.\nIt is **dry**.\n\n* Pine is in.\n\n1. Teak is out.\n";
        let words = read(&span(&[("a.md", Some(was), Some(is))]), 10_000);
        let [page] = words.pages.as_slice() else {
            panic!("{words:?}");
        };
        assert_eq!(page.gone, "## Oak\nOak costs 40 euros. It is dry.\n");
        assert_eq!(page.came, "## Oak\nOak costs 45 euros. It is **dry**.\n");
        assert!(!page.is_cut);
    }

    #[test]
    fn a_title_is_not_told_as_a_line_also_with_a_mark_in_it() {
        let (was, is) = ("# \\# Rope\n\nOld.\n", "# \\# Ropes\n\nNew.\n");
        let words = read(&span(&[("a.md", Some(was), Some(is))]), 10_000);
        assert_eq!(words.pages[0].gone, "Old.\n");
        assert_eq!(words.pages[0].came, "New.\n");
    }

    #[test]
    fn words_that_went_to_another_page_changed_nothing() {
        let words = read(
            &span(&[
                (
                    "a.md",
                    Some("# A\n\nOne. Two is here.\n"),
                    Some("# A\n\nOne.\n"),
                ),
                ("b.md", None, Some("Two is here.\n")),
                ("brief.md", None, None),
            ]),
            10_000,
        );
        assert!(words.pages.is_empty(), "{words:?}");
        assert_eq!(words.unchanged, 3);
    }

    #[test]
    fn a_long_paragraph_is_told_by_the_sentences_that_changed() {
        let long = "This sentence stays as it was. ".repeat(12);
        let was = format!("Oak is cheap. {long}Pine is dear.\n");
        let is = format!("Oak is dear. {long}Pine is cheap.\n");
        let words = read(&span(&[("a.md", Some(&was), Some(&is))]), 10_000);
        assert_eq!(
            words.pages[0].gone,
            "Oak is cheap. \u{2026} Pine is dear.\n"
        );
    }

    #[test]
    fn what_of_a_gone_sentence_still_stands_is_told_apart() {
        let was = "The mill runs on water; a motor was too noisy. The gate is shut at night.\n";
        let is = "The mill runs on water until October.\n";
        let span = span(&[("a.md", Some(was), Some(is))]);
        let said = |_: &HashSet<String>| HashSet::from(["The gate is shut at night".to_owned()]);
        let words = changed(&span, &Policy::default(), 10_000, &said);
        let still = "The mill runs on water\nThe gate is shut at night.\n";
        assert_eq!(words.pages[0].still, still);
        assert!(words.still_says("The gate is shut at night"));
        // One that stands beside one that does not is no reason to refuse.
        assert!(!words.still_says("A motor was too noisy. The gate is shut at night."));
        assert!(!words.still_says("a motor was too noisy"));
    }

    #[test]
    fn what_has_no_room_is_named_and_pages_that_lost_words_come_first() {
        let long = |word: &str| {
            let lines = (0..100).map(|at| format!("- {word} number {at} is on this line\n"));
            lines.collect::<String>()
        };
        let (new, was, is) = (long("new"), long("old"), long("now"));
        let all = span(&[
            ("a.md", None, Some(&new)),
            ("b.md", Some(&was), Some(&is)),
            ("c.md", None, Some("Short and new.\n")),
        ]);
        let words = read(&all, 2000);
        let told: Vec<(usize, bool)> = words.pages.iter().map(|it| (it.at, it.is_cut)).collect();
        assert_eq!(told, [(1, true), (0, true), (2, false)]);
        let page = &words.pages[0];
        assert!(page.gone.ends_with("\u{2026}\n") && page.came.ends_with("\u{2026}\n"));
        let sizes = words
            .pages
            .iter()
            .map(|it| it.title.len() + it.gone.len() + it.still.len() + it.came.len() + AROUND);
        let size: usize = sizes.sum();
        assert!((1800..=2000).contains(&size), "{size}");

        let words = read(&all, 800);
        assert_eq!(words.pages[0].at, 1);
        assert_eq!(words.left_out, ["a.md"]);
        assert_eq!(words.pages.len(), 2);
    }
}
