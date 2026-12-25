//! When the words that somebody quotes from a page were said or written, and
//! whose they are, as the page and its history record it. What they do not
//! record is not known, and nothing here guesses.

use std::sync::LazyLock;

use ahjo_core::Error;
use jiff::ToSpan;
use jiff::civil::Date;
use regex::Regex;

use crate::commits::{self, Version};
use crate::front::{self, Fields};
use crate::inbox::signer;
use crate::quote::{has, plain};
use crate::{Brain, expiry, past};

/// How long after its date an entry may have come onto its page. A list of
/// what happened when starts its lines with dates too, and those say nothing
/// of when the line was written.
const LATE: i64 = 7;

/// What is recorded of some words on a page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Said {
    /// The day they were said or written, such as 2031-02-03.
    pub on: Option<String>,
    /// The day of the commit since which the page has had them. They may be
    /// older.
    pub on_page_since: Option<String>,
    pub whose: Whose,
    /// Which agent or chat, where that is recorded.
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Whose {
    User,
    Agent,
    #[default]
    Unknown,
}

/// Lines of a page whose words are one's, of one day.
#[derive(Debug, Default, PartialEq)]
struct Part {
    text: String,
    whose: Whose,
    name: Option<String>,
    day: Option<String>,
}

impl Brain {
    /// What is recorded of the words `quote` on the page `name`, which has
    /// them. `is_chat` knows the names that chats sign their commits with.
    pub fn said(
        &self,
        name: &str,
        quote: &str,
        is_chat: &dyn Fn(&str) -> bool,
    ) -> Result<Said, Error> {
        let (_, page, text) = self.text(name)?;
        let quote = plain(quote);
        let versions = self.own(commits::history(&self.folder.root, &page.path, None)?)?;
        let brought = self.brought(&versions, &quote)?;
        let on_page_since = brought.map(|at| versions[at].time[..10].to_owned());
        let split = front::split(&text);
        let fields = Fields::read(&split);
        let first = brought.filter(|at| at + 1 == versions.len());
        let signed = brought.and_then(|at| signer(&versions[at].message, is_chat));
        let parts = if page.origin == "desk" {
            // Only as Desk itself wrote it.
            let is_desks = (brought.map(|at| &versions[at].message))
                .is_some_and(|message| message.starts_with("desk: "));
            match is_desks && signed.is_none() {
                true => of_desk(split.body),
                false => Vec::new(),
            }
        } else if page.kind == "user-note" && page.origin == "ahjo-brain" {
            // The app's own notes: the user's words as they first kept them.
            let day = on_page_since.clone().filter(|_| first.is_some());
            let whose = match day.is_some() && signed.is_none() {
                true => Whose::User,
                false => Whose::Unknown,
            };
            vec![Part {
                text: split.body.to_owned(),
                day: day.filter(|_| whose == Whose::User),
                whose,
                name: None,
            }]
        } else {
            let handed = first.filter(|at| versions[*at].message.starts_with("Inbox: "));
            // A stored document's page shows the document's words.
            let handed = handed.filter(|_| fields.get("sha256").is_none());
            let handed = handed.and_then(|_| handed_on(split.body, signed));
            match handed {
                Some(part) if has(&plain(&part.text), &quote) => vec![part],
                _ => dated(split.body, on_page_since.as_deref()),
            }
        };
        let mut found = parts.iter().filter(|part| has(&plain(&part.text), &quote));
        let said = Said {
            on_page_since,
            ..Said::default()
        };
        let Some(one) = found.next() else {
            return Ok(said);
        };
        let is_same = |other: &Part| {
            (other.whose, &other.name, &other.day) == (one.whose, &one.name, &one.day)
        };
        Ok(match found.all(is_same) {
            true => Said {
                on: one.day.clone(),
                whose: one.whose,
                name: one.name.clone(),
                ..said
            },
            // It is there more than once, and no one can tell which is meant.
            false => said,
        })
    }

    /// `versions` without those of another page: Git also follows a new page
    /// to one that is much like it and is still there.
    fn own(&self, mut versions: Vec<Version>) -> Result<Vec<Version>, Error> {
        let came: Vec<usize> = (versions.windows(2).enumerate())
            .filter(|(_, pair)| pair[0].path != pair[1].path)
            .map(|(at, _)| at)
            .collect();
        let was: Vec<(String, &str)> = (came.iter())
            .map(|at| (versions[*at].commit.clone(), versions[at + 1].path.as_str()))
            .collect();
        let still = past::texts_of(self, &was)?;
        let copied = came.iter().zip(still).find(|(_, text)| text.is_some());
        if let Some((at, _)) = copied {
            versions.truncate(at + 1);
        }
        Ok(versions)
    }

    /// Which of `versions`, the newest first, brought `quote` onto the page
    /// to stay. None when it is not committed.
    fn brought(&self, versions: &[Version], quote: &str) -> Result<Option<usize>, Error> {
        let files: Vec<(String, &str)> = (versions.iter())
            .map(|version| (version.commit.clone(), version.path.as_str()))
            .collect();
        let texts = past::texts_of(self, &files)?;
        let with = texts.iter().take_while(|text| {
            text.as_ref().is_some_and(|text| {
                let split = front::split(text);
                has(&plain(split.body), quote) || has(&plain(split.front), quote)
            })
        });
        Ok(with.count().checked_sub(1))
    }
}

/// What an agent handed the brain for its inbox, as it is on the page that
/// was made of it, and the day.
fn handed_on(body: &str, chat: Option<&str>) -> Option<Part> {
    let (words, rest) = body.rsplit_once("\n\nHanded to the brain on ")?;
    let day = rest.get(..10).filter(|day| expiry::is_date(day))?;
    // Words in quotation marks are somebody else's.
    let is_quoting = |line: &&str| {
        line.trim_start().starts_with('>') || line.contains(['"', '\u{201c}', '\u{201d}'])
    };
    let own: Vec<&str> = (words.split("\n\n"))
        .filter(|paragraph| !paragraph.lines().any(|line| is_quoting(&line)))
        .collect();
    Some(Part {
        text: own.join("\n\n"),
        whose: Whose::Agent,
        name: chat.map(str::to_owned),
        day: Some(day.to_owned()),
    })
}

/// The words on a page that Ahjo Desk wrote (`engine/desk`, page.rs): each
/// round has what an agent asked, then what the user answered. An agent's
/// question may hold any text, so a round that is not built just so has no
/// words of anyone's.
fn of_desk(body: &str) -> Vec<Part> {
    static USER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^(.+)'s answers on the .+ decision desk, as text: ").unwrap()
    });
    static ROUND: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^## Round ([1-9]\d{0,5}): ").unwrap());
    let lines: Vec<&str> = body.lines().collect();
    let number = |line: &str| ROUND.captures(line)?[1].parse::<u32>().ok();
    let rounds: Vec<(usize, u32)> = (lines.iter().enumerate())
        .filter_map(|(at, line)| Some((at, number(line)?)))
        .collect();
    let Some((first, _)) = rounds.first() else {
        return Vec::new();
    };
    let before = lines[..*first].join("\n");
    let Some(user) = USER.captures(&before).map(|found| found[1].to_owned()) else {
        return Vec::new();
    };
    // The last round comes first.
    if !rounds.is_sorted_by(|one, next| one.1 > next.1) {
        return Vec::new();
    }
    let ends = (rounds.iter().skip(1).map(|(at, _)| *at)).chain([lines.len()]);
    (rounds.iter().zip(ends))
        .flat_map(|((from, _), to)| of_round(&lines[*from..to], &user).unwrap_or_default())
        .collect()
}

fn of_round(lines: &[&str], user: &str) -> Option<Vec<Part>> {
    static ASKED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^Asked ([\d-]{10}) by (.+) \([^()]*\); answered ([\d-]{10})\.$").unwrap()
    });
    static QUESTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^### Q(\d+)\. ").unwrap());
    let ["", asked, ..] = lines.get(1..)? else {
        return None;
    };
    let head = ASKED.captures(asked)?;
    let day = |at: usize| Some(head[at].to_owned()).filter(|day| expiry::is_date(day));
    let (asked, answered) = (day(1)?, day(3)?);
    let asker = Some(head[2].to_owned()).filter(|name| name != "an agent");

    let questions: Vec<usize> = (lines.iter().enumerate())
        .filter(|(_, line)| QUESTION.is_match(line))
        .map(|(at, _)| at)
        .collect();
    let mark = format!("**{user}:** ");
    let answers: Vec<usize> = (lines.iter().enumerate())
        .filter(|(_, line)| line.starts_with(&mark))
        .map(|(at, _)| at)
        .collect();
    // An answer to each question, then one to the round.
    let is_whole = answers.len() == questions.len() + 1
        && (questions.iter().enumerate()).all(|(at, line)| {
            QUESTION
                .captures(lines[*line])
                .is_some_and(|found| found[1] == (at + 1).to_string())
                && *line < answers[at]
                && answers[at] < *questions.get(at + 1).unwrap_or(&answers[at + 1])
        });
    let is_blank = |lines: &[&str]| lines.iter().all(|line| line.trim().is_empty());
    let nexts = questions.iter().skip(1).chain(answers.last());
    let is_whole = is_whole
        && (answers[..questions.len()].iter().zip(nexts))
            .all(|(answer, next)| is_blank(&lines[answer + 1..*next]));
    if !is_whole {
        return None;
    }

    let mut parts = Vec::new();
    // What the desk says of an earlier round or of a document is no one's.
    let is_desks = |line: &str| {
        line.starts_with("Follows round ") || line.starts_with("**Document to mark:**")
    };
    let mut asks = |lines: &[&str]| {
        parts.extend(lines.split(|line| is_desks(line)).map(|lines| Part {
            text: lines.join("\n"),
            whose: match asker.as_deref() == Some(user) {
                true => Whose::User,
                false => Whose::Agent,
            },
            name: asker.clone().filter(|name| name != user),
            day: Some(asked.clone()),
        }));
    };
    asks(&lines[..1]);
    asks(&lines[3..*questions.first().unwrap_or(&answers[0])]);
    for (question, answer) in questions.iter().zip(&answers) {
        asks(&lines[*question..*answer]);
    }
    let of_user = |text: String, day: Option<&String>| Part {
        text,
        whose: Whose::User,
        name: None,
        day: day.cloned(),
    };
    let (last, others) = answers.split_last()?;
    parts.extend((others.iter()).map(|at| of_user(lines[*at].to_owned(), Some(&answered))));
    // The comment on the round has lines of its own, up to its closing mark.
    let more = match lines[*last].split_once(": \"") {
        Some((_, comment)) if !comment.ends_with('"') => {
            let end = lines[last + 1..]
                .iter()
                .position(|line| line.ends_with('"'))?;
            end + 1
        }
        _ => 0,
    };
    let end = last + more + 1;
    parts.push(of_user(lines[*last..end].join("\n"), Some(&answered)));

    let mut talks = (lines[end..].iter()).filter(|line| **line == "**Conversation:**");
    let is_one = talks.next().is_some() && talks.next().is_none();
    let talk = lines[end..]
        .iter()
        .skip_while(|line| **line != "**Conversation:**");
    for line in talk.skip(1).filter(|_| is_one) {
        let Some((author, text)) = (line.strip_prefix("- ")).and_then(|line| line.split_once(": "))
        else {
            continue;
        };
        let author = author.split(" (").next().unwrap_or(author);
        // The desk keeps no day of it on the page.
        parts.push(match author == user {
            true => of_user(text.to_owned(), None),
            false => Part {
                text: text.to_owned(),
                whose: Whose::Agent,
                name: Some(author.to_owned()),
                day: None,
            },
        });
    }
    Some(parts)
}

/// The body in parts of one date each: that of the entry a line is in, which
/// a heading, a list's item or a paragraph begins with. `since` is when the
/// words came onto the page.
fn dated(body: &str, since: Option<&str>) -> Vec<Part> {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(#{1,6})\s+(.*)$").unwrap());
    static ITEM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\s*)(?:[-*+]|\d+[.)])\s+(.*)$").unwrap());
    let written = (since.map_or_else(expiry::today, str::to_owned)).parse::<Date>();
    let is_entry = |day: &String| {
        let (Ok(day), Ok(written)) = (day.parse::<Date>(), &written) else {
            return false;
        };
        // The commit may be of the day before, by its own clock.
        day <= written.saturating_add(1.day()) && *written <= day.saturating_add(LATE.days())
    };
    let day_of = |text: &str| entry_day(text).map(|day| Some(day).filter(is_entry));

    // The days of the headings a line is under, by their level.
    let mut headings: Vec<(usize, Option<String>)> = Vec::new();
    // Of the list's items: how far in each is.
    let mut items: Vec<(usize, Option<String>)> = Vec::new();
    let mut paragraph: Option<Option<String>> = None;
    let mut was_blank = true;
    let mut parts: Vec<Part> = Vec::new();
    for line in body.lines() {
        let is_blank = line.trim().is_empty();
        let indent = line.len() - line.trim_start().len();
        if is_blank {
            paragraph = None;
        } else if let Some(heading) = HEADING.captures(line) {
            let level = heading[1].len();
            headings.retain(|(other, _)| *other < level);
            let under = headings.last().and_then(|(_, day)| day.clone());
            headings.push((level, day_of(&heading[2]).unwrap_or(under)));
            items.clear();
            paragraph = None;
        } else if let Some(item) = ITEM.captures(line) {
            items.retain(|(other, _)| *other < indent);
            let under = (items.last().or(headings.last())).and_then(|(_, day)| day.clone());
            items.push((indent, day_of(&item[2]).unwrap_or(under)));
            paragraph = None;
        } else if was_blank {
            items.retain(|(other, _)| *other < indent);
            paragraph = day_of(line);
        }
        was_blank = is_blank;
        let around = items.last().or(headings.last());
        let day = paragraph
            .clone()
            .unwrap_or_else(|| around.and_then(|(_, day)| day.clone()));
        match parts.last_mut() {
            Some(part) if part.day == day => {
                part.text.push('\n');
                part.text.push_str(line);
            }
            _ => parts.push(Part {
                text: line.to_owned(),
                day,
                ..Part::default()
            }),
        }
    }
    parts
}

/// The day that `text` begins with as an entry's date: alone, or set off
/// from what follows, and no end of a longer time.
fn entry_day(text: &str) -> Option<String> {
    let text = text.trim_start_matches(['*', '_', '(', '[']);
    let day = text.get(..10).filter(|day| expiry::is_date(day))?;
    let rest = text[10..].trim_start_matches(['*', '_', ')', ']']);
    let after = rest.trim_start();
    let is_set_off = after.is_empty()
        || after.starts_with([':', ',', '.', '|', '\u{b7}', '\u{2013}', '\u{2014}', '('])
        || rest.starts_with(" - ");
    let next = after.trim_start_matches(|letter: char| !letter.is_alphanumeric());
    let is_range = next.get(..10).is_some_and(expiry::is_date)
        || rest.starts_with(['\u{2013}', '\u{2014}'])
            && next.starts_with(|letter: char| letter.is_ascii_digit());
    (is_set_off && !is_range).then(|| day.to_owned())
}
