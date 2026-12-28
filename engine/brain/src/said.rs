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

/// What the desk says of an asker without a name.
const AN_AGENT: &str = "an agent";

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
    /// them. `is_chat` knows the names that chats sign their commits with, and
    /// `account` is the computer's: older desk records say that it asked, where
    /// an agent gave no name.
    pub fn said(
        &self,
        name: &str,
        quote: &str,
        is_chat: &dyn Fn(&str) -> bool,
        account: Option<&str>,
    ) -> Result<Said, Error> {
        let (_, page, text) = self.text(name)?;
        let quote = plain(quote);
        let versions = self.own(commits::history(&self.folder.root, &page.path, None)?)?;
        let brought = self.brought(&versions, &quote)?;
        let on_page_since = (brought.as_ref()).map(|(at, _)| versions[*at].time[..10].to_owned());
        let split = front::split(&text);
        let parts = if page.origin == "desk" {
            of_desk(split.body, account)
        } else {
            let handed = brought.filter(|(at, _)| {
                at + 1 == versions.len() && versions[*at].message.starts_with("Inbox: ")
            });
            // A stored document's page shows the document's words.
            let is_document = Fields::read(&split).get("sha256").is_some();
            let handed = handed.filter(|_| !is_document).and_then(|(at, text)| {
                let signed = signer(&versions[at].message, is_chat);
                handed_on(front::split(&text).body, signed)
            });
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
    /// to stay, and the page as it was then. None when it is not committed.
    fn brought(&self, versions: &[Version], quote: &str) -> Result<Option<(usize, String)>, Error> {
        let files: Vec<(String, &str)> = (versions.iter())
            .map(|version| (version.commit.clone(), version.path.as_str()))
            .collect();
        let texts = past::texts_of(self, &files)?.into_iter().map_while(|text| {
            text.filter(|text| {
                let split = front::split(text);
                has(&plain(split.body), quote) || has(&plain(split.front), quote)
            })
        });
        Ok(texts.enumerate().last())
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
/// round has what an agent asked, then what the user answered.
fn of_desk(body: &str, account: Option<&str>) -> Vec<Part> {
    static INTRO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^(.+?)'s answers on the ").unwrap());
    static ROUND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^## Round \d+: ").unwrap());
    let Some(user) = INTRO.captures(body) else {
        return Vec::new();
    };
    let lines: Vec<&str> = body.lines().collect();
    // What is before the first round is the desk's own.
    let rounds = lines.chunk_by(|_, next| !ROUND.is_match(next)).skip(1);
    rounds
        .flat_map(|round| of_round(round, &user[1], account).unwrap_or_default())
        .collect()
}

fn of_round(lines: &[&str], user: &str, account: Option<&str>) -> Option<Vec<Part>> {
    static ASKED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^Asked ([\d-]{10}) by (.+) \([^()]*\); answered ([\d-]{10})\.$").unwrap()
    });
    let head = ASKED.captures(lines.get(2)?)?;
    let day = |at: usize| Some(head[at].to_owned()).filter(|day| expiry::is_date(day));
    let (asked, answered) = (day(1)?, day(3)?);

    // An answer to each question, if the round has any, then one to it all.
    let mark = format!("**{user}:** ");
    let answers: Vec<usize> = (lines.iter().enumerate())
        .filter(|(_, line)| line.starts_with(&mark))
        .map(|(at, _)| at)
        .collect();
    let (last, others) = answers.split_last()?;

    let mut parts = Vec::new();
    // What the desk says of a round or of a document is no one's.
    let is_desks = |line: &&str| {
        *line == lines[2]
            || line.starts_with("Follows round ")
            || line.starts_with("**Document to mark:**")
    };
    // An older record has the computer's account there where an agent gave no
    // name, so with the user's name it is not known who asked.
    let is_agents = &head[2] != user;
    let is_name = |asker: &str| {
        let is = |other: &str| asker.eq_ignore_ascii_case(other);
        !is(user) && !account.is_some_and(is) && !is(AN_AGENT) && !is("agent")
    };
    let asker = head[2].split(" (").next().filter(|asker| is_name(asker));
    let of_user = |text: String, day: Option<&String>| Part {
        text,
        whose: Whose::User,
        name: None,
        day: day.cloned(),
    };
    let mut from = 0;
    for at in &answers {
        let own = lines[from..*at].split(is_desks).filter(|_| is_agents);
        parts.extend(own.map(|lines| Part {
            text: lines.join("\n"),
            whose: Whose::Agent,
            name: asker.map(str::to_owned),
            day: Some(asked.clone()),
        }));
        from = at + 1;
    }
    let to_questions = others
        .iter()
        .filter_map(|at| to_question(lines[*at], &mark));
    parts.extend(to_questions.map(|text| of_user(text.to_owned(), Some(&answered))));
    let Some(own) = verdict(lines[*last], &mark) else {
        return Some(parts);
    };
    // The comment on the round has lines of its own, up to its closing mark.
    let more = match own.has_comment && !lines[*last].ends_with('"') {
        true => {
            let rest = &lines[last + 1..];
            rest.iter().position(|line| line.ends_with('"'))? + 1
        }
        false => 0,
    };
    let end = last + more + 1;
    let text = (own.text).map(|first| [&[first], &lines[last + 1..end]].concat().join("\n"));
    parts.extend(text.map(|text| of_user(text, Some(&answered))));

    let talk = lines[end..]
        .iter()
        .skip_while(|line| **line != "**Conversation:**");
    for line in talk.skip(1) {
        let Some((author, text)) = (line.strip_prefix("- ")).and_then(|line| line.split_once(": "))
        else {
            continue;
        };
        // The desk keeps no day of it on the page.
        parts.push(match author == user {
            true => of_user(text.to_owned(), None),
            false => Part {
                text: text.to_owned(),
                whose: Whose::Agent,
                name: author.split(" (").next().map(str::to_owned),
                day: None,
            },
        });
    }
    Some(parts)
}

/// What on the first line of the answer to a round is the user's own.
struct Own<'a> {
    /// The verdict comes along where it is one of the desk's own.
    text: Option<&'a str>,
    has_comment: bool,
}

/// What of the round's answer, the line `whole`, is the user's own, and not
/// the name of an option or what a check said.
fn verdict<'a>(whole: &'a str, mark: &str) -> Option<Own<'a>> {
    static KNOWN: LazyLock<Regex> = LazyLock::new(|| {
        let words = "accept(?:ed)?|sen[dt] back|acknowledge|reject(?:ed)?|move on\
            |another round|can't do this|closed the work|answered elsewhere|(?:his )?words only\
            |marks only(?: \\(\\d+ (?:pin|mark)s?\\))?|answered \\d+ of \\d+ questions\
            |\\d+ files?";
        let more = r"(?: \+ \d+ (?:pin|mark)s?)?(?: \+ \d+ files?|, with \d+ (?:file|picture)s?)?";
        Regex::new(&format!(r#"^\*\*(?:done|(?:{words}){more})\*\*(?:$|: ")"#)).unwrap()
    });
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^(?:picked \*\*|\*\*done, ).*?\*\*(?:$|: "(.*)$)"#).unwrap()
    });
    let line = &whole[mark.len()..];
    if let Some(known) = KNOWN.find(line) {
        return Some(Own {
            text: Some(whole),
            has_comment: !known.as_str().ends_with('*'),
        });
    }
    let text = (NAMED.captures(line)?.get(1)).map(|words| words.as_str());
    Some(Own {
        text,
        has_comment: text.is_some(),
    })
}

/// What is the user's own in the answer to a question, the line `whole`.
fn to_question<'a>(whole: &'a str, mark: &str) -> Option<&'a str> {
    static KNOWN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^(?:skipped$|\d+ (?:pin|mark)s? only$|wrote ")"#).unwrap());
    let line = &whole[mark.len()..];
    if KNOWN.is_match(line) {
        return Some(whole);
    }
    let picked = (line.strip_prefix("picked "))
        .or_else(|| line.strip_prefix("took the recommendation, "))?;
    Some(picked.split_once(" \u{2014} \"")?.1)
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
        // One of a day to come says what is planned, not when that was said.
        day <= *written && *written <= day.saturating_add(LATE.days())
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
