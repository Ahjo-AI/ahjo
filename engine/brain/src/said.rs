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
        let on_page_since = (brought.as_ref()).map(|(at, _)| versions[*at].time[..10].to_owned());
        let split = front::split(&text);
        let parts = if page.origin == "desk" {
            // As the desk wrote it: what others did to the page since may
            // have put its words elsewhere.
            brought.map_or_else(Vec::new, |(at, text)| {
                let signed = signer(&versions[at].message, is_chat);
                let messages = (versions[at..].iter().map(|it| it.message.as_str()))
                    .filter(|message| signer(message, is_chat).is_none());
                match signed {
                    None => of_desk(front::split(&text).body, messages),
                    Some(_) => Vec::new(),
                }
            })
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
/// round has what an agent asked, then what the user answered. An agent's
/// question may hold any text, also one that is built like more questions,
/// answers and rounds, so a round counts only where that agrees with what the
/// desk says itself: which rounds its `messages` in Git name, and how many
/// questions the round's answer is to.
fn of_desk<'a>(body: &str, messages: impl Iterator<Item = &'a str> + Clone) -> Vec<Part> {
    static MESSAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^desk: (.+?)'s answers, (.+)$").unwrap());
    static ROUND: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^## Round ([1-9]\d{0,5}): ").unwrap());
    let Some(user) = (messages.clone().next())
        .and_then(|message| MESSAGE.captures(message))
        .map(|found| found[1].to_owned())
    else {
        return Vec::new();
    };
    let lines: Vec<&str> = body.lines().collect();
    let rounds: Vec<(usize, u32)> = (lines.iter().enumerate())
        .filter_map(|(at, line)| Some((at, ROUND.captures(line)?[1].parse().ok()?)))
        .collect();
    let id = (lines.iter()).find_map(|line| line.strip_prefix("# ")?.split(": ").next());
    let (Some(id), Some((first, _))) = (id, rounds.first()) else {
        return Vec::new();
    };
    let is_named = |number: u32| {
        let name = format!("{id} round {number}");
        (messages.clone())
            .filter_map(|message| MESSAGE.captures(message))
            .any(|found| found[1] == user && found[2].split(", ").any(|round| round == name))
    };
    let intro = format!("{user}'s answers on the ");
    let is_desks = lines[..*first].iter().any(|line| line.starts_with(&intro))
        // The last round comes first.
        && rounds.is_sorted_by(|one, next| one.1 > next.1)
        && rounds.iter().all(|(_, number)| is_named(*number));
    if !is_desks {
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

    let questions: Vec<usize> = (lines.iter().enumerate())
        .filter(|(_, line)| QUESTION.is_match(line))
        .map(|(at, _)| at)
        .collect();
    let mark = format!("**{user}:** ");
    let answers: Vec<usize> = (lines.iter().enumerate())
        .filter(|(_, line)| line.starts_with(&mark))
        .map(|(at, _)| at)
        .collect();
    let (last, others) = answers.split_last()?;
    // Nothing an agent wrote comes to be the last answer: the desk writes it
    // after all that was asked.
    let (count, verdict) = verdict(lines, *last, &mark);
    // An answer to each question, then one to the round.
    let is_whole = questions.len() == count
        && others.len() == count
        && (questions.iter().enumerate()).all(|(at, line)| {
            QUESTION
                .captures(lines[*line])
                .is_some_and(|found| found[1] == (at + 1).to_string())
                && *line < answers[at]
                && answers[at] < *questions.get(at + 1).unwrap_or(last)
        });
    let is_blank = |lines: &[&str]| lines.iter().all(|line| line.trim().is_empty());
    let nexts = questions.iter().skip(1).chain([last]);
    let is_whole = is_whole
        && (others.iter().zip(nexts)).all(|(answer, next)| is_blank(&lines[answer + 1..*next]));
    if !is_whole {
        return None;
    }

    let mut parts = Vec::new();
    // What the desk says of an earlier round or of a document is no one's.
    let is_desks = |line: &str| {
        line.starts_with("Follows round ") || line.starts_with("**Document to mark:**")
    };
    // Whoever asks says who that is, so the user's name there proves nothing.
    let is_agents = &head[2] != user;
    let mut asks = |lines: &[&str]| {
        let own = lines.split(|line| is_desks(line)).filter(|_| is_agents);
        parts.extend(own.map(|lines| Part {
            text: lines.join("\n"),
            whose: Whose::Agent,
            // The desk puts the computer's account there when an agent gives
            // no name, which would read as the user's.
            name: None,
            day: Some(asked.clone()),
        }));
    };
    asks(&lines[..1]);
    asks(&lines[3..*questions.first().unwrap_or(last)]);
    for (question, answer) in questions.iter().zip(others) {
        asks(&lines[*question..*answer]);
    }
    let of_user = |text: String, day: Option<&String>| Part {
        text,
        whose: Whose::User,
        name: None,
        day: day.cloned(),
    };
    for (question, answer) in questions.iter().zip(others) {
        let said = to_question(&lines[*question..=*answer], &mark);
        parts.extend(said.map(|text| of_user(text.to_owned(), Some(&answered))));
    }
    let Some(own) = verdict else {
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
        // An agent gives its own name, which may be the user's and more: the
        // desk refuses only the user's alone.
        let is_users = author == user && !text.contains(": ");
        if !is_users && author.starts_with(user) {
            continue;
        }
        // The desk keeps no day of it on the page.
        parts.push(match is_users {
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

/// How many questions the round's answer, on line `at`, is to, and what of it
/// is the user's own; none where that cannot be told from the name of an
/// option or from what a check said.
fn verdict<'a>(lines: &[&'a str], at: usize, mark: &str) -> (usize, Option<Own<'a>>) {
    static KNOWN: LazyLock<Regex> = LazyLock::new(|| {
        let words = "accept(?:ed)?|sen[dt] back|acknowledge|reject(?:ed)?|move on\
            |another round|can't do this|closed the work|answered elsewhere|(?:his )?words only\
            |marks only(?: \\(\\d+ (?:pin|mark)s?\\))?|answered \\d+ of (\\d+) questions\
            |\\d+ files?";
        let more = r"(?: \+ \d+ (?:pin|mark)s?)?(?: \+ \d+ files?|, with \d+ (?:file|picture)s?)?";
        Regex::new(&format!(r#"^\*\*(?:done|(?:{words}){more})\*\*(?:$|: ")"#)).unwrap()
    });
    static PICKED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^picked \*\*(.+?)\*\*(?:$|: "(.*)$)"#).unwrap());
    static CHECKED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^\*\*done, .*?\*\*(?:$|: "(.*)$)"#).unwrap());
    let whole = lines[at];
    let line = &whole[mark.len()..];
    if let Some(known) = KNOWN.captures(line) {
        let count = known.get(1).and_then(|count| count.as_str().parse().ok());
        let own = Own {
            text: Some(whole),
            has_comment: !known[0].ends_with('*'),
        };
        return (count.unwrap_or(0), Some(own));
    }
    let comment = |found: &regex::Captures<'a>, at: usize| {
        let text = found.get(at).map(|words| words.as_str());
        Own {
            text,
            has_comment: text.is_some(),
        }
    };
    if let Some(picked) = PICKED.captures(line) {
        let is_clear = !is_in_an_option(&lines[..at], &picked[1], "**");
        return (0, is_clear.then_some(comment(&picked, 2)));
    }
    // What the check said is nowhere else on the page. Where it holds the
    // marks after it itself, the desk's own come later.
    if let Some(done) = CHECKED.captures(line) {
        let rest = done.get(1).map_or("", |words| words.as_str());
        let is_clear = !lines[at + 1..]
            .iter()
            .chain([&rest])
            .any(|it| it.contains("**"));
        return (0, is_clear.then_some(comment(&done, 1)));
    }
    (0, None)
}

/// What is the user's own in the answer to a question, the last of `lines`.
fn to_question<'a>(lines: &[&'a str], mark: &str) -> Option<&'a str> {
    static KNOWN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^(?:skipped$|\d+ (?:pin|mark)s? only$|wrote ")"#).unwrap());
    let (whole, asked) = lines.split_last()?;
    let line = &whole[mark.len()..];
    if KNOWN.is_match(line) {
        return Some(whole);
    }
    let picked = (line.strip_prefix("picked "))
        .or_else(|| line.strip_prefix("took the recommendation, "))?;
    let (option, comment) = picked.split_once(" \u{2014} \"")?;
    (!is_in_an_option(asked, option, "\u{2014}\"")).then_some(comment)
}

/// Whether one of the options that `asked` lists has the last of `names` with
/// `after` right behind it, so that a mark there is not the desk's.
fn is_in_an_option(asked: &[&str], names: &str, after: &str) -> bool {
    let bare = |text: &str| text.split_whitespace().collect::<String>();
    let name = names.rsplit(", ").next().unwrap_or(names);
    let name = bare(name) + after;
    let mut options = asked.iter().filter(|line| line.starts_with("- "));
    options.any(|line| bare(line).contains(&name))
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
