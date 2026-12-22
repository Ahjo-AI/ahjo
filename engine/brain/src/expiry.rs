//! Dates after which a page, or a part of one, no longer holds: `expires:`
//! in the front matter, or `<!-- expires: YYYY-MM-DD -->` on a line of its
//! own. It covers the text after it up to a blank line or the next marker; or
//! the whole section when it is right under a heading, or above one. The day
//! itself still holds, and days are UTC's.

use std::ops::Range;
use std::sync::LazyLock;

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use regex::Regex;
use serde::{Deserialize, Serialize};

/// A marked part of a page.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Part {
    /// The marker's line in the body, from 0.
    pub line: usize,
    pub until: String,
}

/// What a line of a body is.
#[derive(PartialEq)]
enum Line {
    Text,
    /// Of a fenced block, its fences included.
    Code,
    Comment,
    /// An expiry marker, and its date where that is a real day.
    Marker(Option<String>),
}

fn read(body: &str) -> Vec<Line> {
    static FENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}(`{3,}|~{3,})(.*)$").unwrap());
    static MARKER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}<!--\s*expires\b").unwrap());
    static DATED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}<!--\s*expires:\s*(\S+)\s*-->[ \t]*$").unwrap());
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ {0,3}<!--").unwrap());
    let mut fence: Option<&str> = None;
    let mut is_comment = false;
    let kind = |line| {
        let mark = FENCE.captures(line).and_then(|found| {
            let (mark, rest) = (found.get(1)?.as_str(), found.get(2)?.as_str());
            Some((mark, rest))
        });
        if let Some(open) = fence {
            let closes = mark.is_some_and(|(mark, rest)| {
                mark[..1] == open[..1] && mark.len() >= open.len() && rest.trim().is_empty()
            });
            if closes {
                fence = None;
            }
            Line::Code
        } else if is_comment {
            is_comment = !line.contains("-->");
            Line::Comment
        } else if let Some((mark, _)) = mark {
            fence = Some(mark);
            Line::Code
        } else if MARKER.is_match(line) {
            let day = DATED.captures(line).map(|found| found[1].to_owned());
            Line::Marker(day.filter(|day| is_date(day)))
        } else if COMMENT.is_match(line) {
            is_comment = !line.contains("-->");
            Line::Comment
        } else {
            Line::Text
        }
    };
    body.lines().map(kind).collect()
}

/// The marked parts of `body`, and what is wrong with its markers. A marker
/// inside code or a longer comment is an example.
pub fn parts(body: &str) -> (Vec<Part>, Vec<String>) {
    let (mut parts, mut errors) = (Vec::new(), Vec::new());
    for (at, line) in read(body).into_iter().enumerate() {
        match line {
            Line::Marker(Some(until)) => parts.push(Part { line: at, until }),
            Line::Marker(None) => errors.push(format!(
                "body line {}: expiry marker needs a valid YYYY-MM-DD date",
                at + 1
            )),
            _ => {}
        }
    }
    (parts, errors)
}

/// A part that no longer holds.
#[derive(Debug, PartialEq)]
pub struct Past {
    /// Its lines in the body, marker included.
    pub lines: Range<usize>,
    pub until: String,
    /// The title of the section it is, or is in; empty above the first.
    pub heading: String,
}

/// The parts of `body` that no longer hold on the day `today`, in order. One
/// inside another is not told again, nor a marker with nothing after it.
pub fn past(body: &str, today: &str) -> Vec<Past> {
    let lines: Vec<&str> = body.lines().collect();
    let kinds = read(body);
    let headings = headings(&lines, &kinds);
    let is_blank = |at: usize| kinds[at] == Line::Text && lines[at].trim().is_empty();
    let mut past: Vec<Past> = Vec::new();
    for (at, kind) in kinds.iter().enumerate() {
        let Line::Marker(Some(until)) = kind else {
            continue;
        };
        if until.as_str() >= today || past.last().is_some_and(|last| at < last.lines.end) {
            continue;
        }
        let Some(from) = (at + 1..lines.len()).find(|at| !is_blank(*at)) else {
            continue;
        };
        // Right under a heading it is the section's, and above one too.
        let section = (headings.iter())
            .position(|heading| heading.lines.end == at || heading.lines.start == from);
        let (start, end, heading) = if let Some(of) = section {
            let next = headings[of + 1..]
                .iter()
                .find(|next| next.level <= headings[of].level);
            (
                at.min(headings[of].lines.start),
                next.map(|next| next.lines.start),
                Some(&headings[of]),
            )
        } else {
            let end = (from + 1..lines.len())
                .find(|at| is_blank(*at) || matches!(kinds[*at], Line::Marker(_)));
            let of = headings
                .iter()
                .rev()
                .find(|heading| heading.lines.end <= at);
            (at, end, of)
        };
        past.push(Past {
            lines: start..end.unwrap_or(lines.len()),
            until: until.clone(),
            heading: heading.map_or_else(String::new, |heading| heading.title.clone()),
        });
    }
    past
}

/// What of `body` holds on the day `today`: the text before, between and
/// after the parts that do not.
pub fn holding(body: &str, today: &str) -> Vec<String> {
    let lines: Vec<&str> = body.lines().collect();
    let past = past(body, today);
    let starts = std::iter::once(0).chain(past.iter().map(|part| part.lines.end));
    let ends = (past.iter().map(|part| part.lines.start)).chain([lines.len()]);
    (starts.zip(ends))
        .filter(|(from, to)| from < to)
        .map(|(from, to)| lines[from..to].join("\n"))
        .collect()
}

struct Heading {
    lines: Range<usize>,
    level: usize,
    title: String,
}

fn headings(lines: &[&str], kinds: &[Line]) -> Vec<Heading> {
    static MARKED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}(#{1,6})(?:[ \t]+(.*))?$").unwrap());
    static UNDERLINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}(=+|-+)[ \t]*$").unwrap());
    static UNDERLINED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}[^\s#<>~`|]").unwrap());
    let mut headings: Vec<Heading> = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        if kinds[at] != Line::Text {
            continue;
        }
        if let Some(found) = MARKED.captures(line) {
            let title = found.get(2).map_or("", |title| title.as_str()).trim();
            let bare = title.trim_end_matches('#');
            let is_closed = bare.is_empty() || bare.ends_with([' ', '\t']);
            headings.push(Heading {
                lines: at..at + 1,
                level: found[1].len(),
                title: if is_closed { bare.trim() } else { title }.to_owned(),
            });
        } else if let Some(found) = UNDERLINE.captures(line)
            && at > 0
            && kinds[at - 1] == Line::Text
            && UNDERLINED.is_match(lines[at - 1])
            && !is_item(lines[at - 1])
            && headings.last().is_none_or(|last| last.lines.end != at)
        {
            headings.push(Heading {
                lines: at - 1..at + 1,
                level: if found[1].starts_with('=') { 1 } else { 2 },
                title: lines[at - 1].trim().to_owned(),
            });
        }
    }
    headings
}

fn is_item(line: &str) -> bool {
    let item = line.trim_start();
    let number = item.trim_start_matches(|letter: char| letter.is_ascii_digit());
    ["- ", "* ", "+ "].iter().any(|mark| item.starts_with(mark))
        || (number.len() < item.len() && (number.starts_with(". ") || number.starts_with(") ")))
}

/// Whether `text` is a real day, as `2026-12-31`.
pub fn is_date(text: &str) -> bool {
    text.len() == 10
        && !text.starts_with("0000")
        && text.bytes().enumerate().all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
        && text.parse::<Date>().is_ok()
}

pub fn today() -> String {
    Timestamp::now().to_zoned(TimeZone::UTC).date().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_are_read_outside_code_and_comments() {
        let body = "# H\n\n<!-- expires: 2024-02-29 -->\r\nOld.\n\n~~~md\n\
                    <!-- expires: 2001-02-29 -->\n~~~\n<!--\n<!-- expires: 2030-01-01 -->\n\
                       <!-- expires: 2023-02-29 -->\n<!-- expires 2030-01-01 -->\n";
        let (parts, errors) = super::parts(body);
        let found: Vec<_> = (parts.iter())
            .map(|part| (part.line, part.until.as_str()))
            .collect();
        assert_eq!(found, [(2, "2024-02-29")]);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].starts_with("body line 11: expiry marker"));
    }

    #[test]
    fn a_past_part_is_a_paragraph_an_item_or_a_section() {
        let mark = "<!-- expires: 2024-01-01 -->\n";
        for (body, left) in [
            (format!("A\n\n{mark}old\nold\n\nB"), &["A\n", "\nB"][..]),
            (
                format!("- a\n{mark}- old\n  old\n{mark}- old\n\n- b"),
                &["- a", "\n- b"][..],
            ),
            (
                format!("{mark}\n## old\n\n### old\n\nold\n\n## B\n\nb"),
                &["## B\n\nb"][..],
            ),
            // One inside another goes with it.
            (
                format!("A\n\n{mark}## old\n\n{mark}old\n\n## B"),
                &["A\n", "## B"][..],
            ),
            // Right under its heading, of either form.
            (
                format!("A\n\n## old\n{mark}old\n\n### old\n\nold\n\n## B"),
                &["A\n", "## B"][..],
            ),
            (
                format!("old\n---\n{mark}old\n\nold\n\nB\n=\nb"),
                &["B\n=\nb"][..],
            ),
            // What code holds is no heading, and its blank lines end nothing.
            (
                format!("## old\n{mark}~~~\n## a\n\n~~~\nold\n\n## B"),
                &["## B"][..],
            ),
            (format!("{mark}~~~\nold\n\nold\n~~~\n\nB"), &["\nB"][..]),
            (
                "<!-- expires: 2024-01-02 -->\nstill".to_owned(),
                &["<!-- expires: 2024-01-02 -->\nstill"][..],
            ),
        ] {
            assert_eq!(holding(&body, "2024-01-02"), left, "{body}");
        }
        let body = format!("# A #\n\n{mark}old\n\n## C#\n{mark}old\n");
        let past = past(&body, "2024-01-02");
        let headings: Vec<_> = past.iter().map(|part| part.heading.as_str()).collect();
        assert_eq!(headings, ["A", "C#"]);
    }

    #[test]
    fn a_date_is_a_real_day() {
        for good in ["2024-02-29", "2099-01-01"] {
            assert!(is_date(good), "{good}");
        }
        for bad in [
            "2023-02-29",
            "0000-01-01",
            "30d",
            "2024-2-9",
            "2024-01-01T00:00",
        ] {
            assert!(!is_date(bad), "{bad}");
        }
        assert!(is_date(&today()));
    }
}
