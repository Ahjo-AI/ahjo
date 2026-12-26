//! Dates after which a page, or a part of one, no longer holds: `expires:`
//! in the front matter, or `<!-- expires: YYYY-MM-DD -->` on a line of its
//! own. It covers the text after it up to a blank line or the next marker,
//! and never past the list item it is in; or the whole section when it is
//! right under a heading, or above one. The day itself still holds, and days
//! are UTC's.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

use jiff::{Span, Timestamp, civil::Date, tz::TimeZone};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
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
#[derive(Clone, PartialEq)]
enum Line {
    Text,
    /// Of a block of code, its fences included.
    Code,
    /// Of a comment or other HTML.
    Html,
    /// An expiry marker, and its date where that is a real day.
    Marker(Option<String>),
}

struct Heading {
    lines: Range<usize>,
    level: usize,
    title: String,
}

/// A body as Markdown reads it, in lines from 0.
struct Shape {
    lines: Vec<Line>,
    /// Those that begin a section: not one in a list or a quote.
    headings: Vec<Heading>,
    /// The items of lists, one inside another after it.
    items: Vec<Range<usize>>,
    /// Lines with a marker that marks nothing, as it is beside other text, in
    /// a quote or among other HTML.
    stray: Vec<usize>,
}

impl Shape {
    fn of(body: &str) -> Shape {
        static MARKER: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)<!--\s*expires\b").unwrap());
        static DATED: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)^\s*<!--\s*expires:\s*(\S+)\s*-->\s*$").unwrap());
        let texts: Vec<&str> = body.lines().collect();
        let starts: Vec<usize> = (std::iter::once(0))
            .chain(body.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        let line_at = |byte: usize| starts.partition_point(|start| *start <= byte) - 1;
        let lines_of = |bytes: &Range<usize>| match bytes.is_empty() {
            true => 0..0,
            false => line_at(bytes.start)..line_at(bytes.end - 1) + 1,
        };
        let mut shape = Shape {
            lines: vec![Line::Text; texts.len()],
            headings: Vec::new(),
            items: Vec::new(),
            stray: Vec::new(),
        };
        // How many lists and quotes it is in, and what the open heading says.
        let (mut inside, mut said) = (0, None::<Range<usize>>);
        for (event, bytes) in Parser::new(body).into_offset_iter() {
            match event {
                Event::Start(Tag::CodeBlock(_)) => shape.lines[lines_of(&bytes)].fill(Line::Code),
                Event::Start(Tag::HtmlBlock) => {
                    let mut is_comment = false;
                    let lines = lines_of(&bytes);
                    let begins = |with: &str| texts[lines.start].trim_start().starts_with(with);
                    let (is_alone, is_example) = (begins("<!--"), begins("<pre"));
                    for at in lines {
                        let text = texts[at];
                        shape.lines[at] = Line::Html;
                        if !is_comment && !is_example && MARKER.is_match(text) {
                            if is_alone {
                                let day = DATED.captures(text).map(|found| found[1].to_owned());
                                shape.lines[at] = Line::Marker(day.filter(|day| is_date(day)));
                            } else {
                                shape.stray.push(at);
                            }
                        }
                        let opened = text.rfind("<!--");
                        is_comment = match (opened, text.rfind("-->")) {
                            (Some(opened), Some(closed)) => opened > closed,
                            (Some(_), None) => true,
                            (None, Some(_)) => false,
                            (None, None) => is_comment,
                        };
                    }
                }
                Event::InlineHtml(html) if MARKER.is_match(&html) => {
                    shape.stray.push(line_at(bytes.start));
                }
                Event::Start(tag @ (Tag::List(_) | Tag::Item | Tag::BlockQuote(_))) => {
                    inside += 1;
                    if tag == Tag::Item {
                        shape.items.push(lines_of(&bytes));
                    }
                }
                Event::End(TagEnd::List(_) | TagEnd::Item | TagEnd::BlockQuote(_)) => inside -= 1,
                Event::Start(Tag::Heading { .. }) if inside == 0 => said = Some(0..0),
                Event::End(TagEnd::Heading(level)) if inside == 0 => {
                    let title = &body[said.take().unwrap_or_default()];
                    shape.headings.push(Heading {
                        lines: lines_of(&bytes),
                        level: level as usize,
                        title: title.split_whitespace().collect::<Vec<_>>().join(" "),
                    });
                }
                _ => {
                    if let Some(said) = &mut said {
                        let is_first = said.end == 0;
                        said.start = if is_first { bytes.start } else { said.start };
                        said.end = said.end.max(bytes.end);
                    }
                }
            }
        }
        shape
    }
}

/// The marked parts of `body`, and what is wrong with its markers. A marker
/// inside code or a longer comment is an example.
pub fn parts(body: &str) -> (Vec<Part>, Vec<String>) {
    let (mut parts, mut errors) = (Vec::new(), Vec::new());
    let shape = Shape::of(body);
    let stray: HashSet<usize> = shape.stray.into_iter().collect();
    for (at, line) in shape.lines.into_iter().enumerate() {
        match line {
            Line::Marker(Some(until)) => parts.push(Part { line: at, until }),
            Line::Marker(None) => errors.push(format!(
                "body line {}: expiry marker needs a valid YYYY-MM-DD date",
                at + 1
            )),
            _ if stray.contains(&at) => errors.push(format!(
                "body line {}: an expiry marker stands on a line of its own, outside quotes and \
                 other HTML",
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
/// inside another is not told again, nor a marker with nothing after it. Of
/// markers on lines that follow each other the last one counts, as when
/// somebody renewed a part with another. A section with a part in it that is
/// marked and holds stays whole, and so does one that a marker above it holds.
pub fn past(body: &str, today: &str) -> Vec<Past> {
    let lines: Vec<&str> = body.lines().collect();
    let Shape {
        lines: kinds,
        headings,
        items,
        ..
    } = Shape::of(body);
    let is_blank = |at: usize| kinds[at] == Line::Text && lines[at].trim().is_empty();
    let is_marker = |at: usize| matches!(kinds.get(at), Some(Line::Marker(_)));
    let holds = |kind: &Line| matches!(kind, Line::Marker(Some(until)) if until.as_str() >= today);
    // Where what is the heading's own begins: the markers above it, but for
    // those right under the one before.
    let begins = |of: usize| {
        let at = headings[of].lines.start;
        let before = of.checked_sub(1).map_or(0, |of| headings[of].lines.end);
        let from = match of {
            0 => 0,
            _ => (before..at).find(|at| !is_marker(*at)).unwrap_or(at),
        };
        (from..at)
            .rev()
            .take_while(|at| is_blank(*at) || is_marker(*at))
            .filter(|at| is_marker(*at))
            .last()
            .unwrap_or(at)
    };
    let mut past: Vec<Past> = Vec::new();
    // Markers with nothing but blank lines after them, up to the next one.
    let mut idle = None;
    let mut at = 0;
    while at < lines.len() {
        let first = at;
        at += 1;
        if !is_marker(first) {
            idle = idle.filter(|_| is_blank(first));
            continue;
        }
        while is_marker(at) {
            at += 1;
        }
        // What it covers is in the innermost item that it is in itself.
        let own = (items.iter().rev()).find(|item| item.contains(&(at - 1)));
        let most = own.map_or(lines.len(), |item| item.end);
        let from = (at..lines.len()).find(|at| !is_blank(*at));
        // Right under a heading it is the section's, and above one too.
        let section = (headings.iter())
            .position(|heading| heading.lines.end == first || Some(heading.lines.start) == from)
            .filter(|_| own.is_none());
        let start = idle.take().unwrap_or(first);
        let Some(from) = from else { break };
        if section.is_none() && is_marker(from) {
            idle = Some(start);
            continue;
        }
        if section.is_none() && from >= most {
            continue;
        }
        let Line::Marker(Some(until)) = &kinds[at - 1] else {
            continue;
        };
        if until.as_str() >= today || past.last().is_some_and(|last| first < last.lines.end) {
            continue;
        }
        let (start, end, heading) = if let Some(of) = section {
            let next =
                (of + 1..headings.len()).find(|next| headings[*next].level <= headings[of].level);
            let (start, end) = (start.min(begins(of)), next.map_or(lines.len(), begins));
            if kinds[start..first].iter().chain(&kinds[at..end]).any(holds) {
                continue;
            }
            (start, end, Some(&headings[of]))
        } else {
            let item = (items.iter().rev()).find(|item| item.contains(&from));
            let most = item.map_or(most, |item| item.end.min(most));
            let end = (from + 1..most).find(|at| {
                is_blank(*at)
                    || is_marker(*at)
                    || headings.iter().any(|heading| heading.lines.start == *at)
            });
            let of = (headings.iter().rev()).find(|heading| heading.lines.end <= first);
            (start, end.unwrap_or(most), of)
        };
        past.push(Past {
            lines: start..end,
            until: until.clone(),
            heading: heading.map_or_else(String::new, |heading| heading.title.clone()),
        });
    }
    past
}

/// `body` without its `past` parts, and the text of each, without markers.
pub fn cut(body: &str, past: &[Past]) -> (String, Vec<String>) {
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let markers: Vec<usize> = parts(body).0.iter().map(|part| part.line).collect();
    let is_blank = |line: &str| line.trim().is_empty();
    let (mut left, mut cut) = (String::new(), Vec::new());
    let mut at = 0;
    for part in past {
        left.push_str(&lines[at..part.lines.start].concat());
        at = part.lines.end;
        // Of the blank lines around it one is enough.
        let is_after_blank = (part.lines.start.checked_sub(1)).is_none_or(|at| is_blank(lines[at]));
        if is_after_blank && lines.get(at).is_some_and(|line| is_blank(line)) {
            at += 1;
        }
        // A rule under what stands before it would make a heading of that.
        let is_rule = |line: &&str| {
            let line = line.trim();
            !line.is_empty()
                && (line.trim_matches('-').is_empty() || line.trim_matches('=').is_empty())
        };
        if !is_after_blank && lines.get(at).is_some_and(is_rule) {
            left.push_str(if lines[at - 1].ends_with("\r\n") {
                "\r\n"
            } else {
                "\n"
            });
        }
        let text = (part.lines.clone())
            .filter(|at| !markers.contains(at))
            .map(|at| lines[at]);
        cut.push(
            text.collect::<String>()
                .trim_matches(['\r', '\n'])
                .to_owned(),
        );
    }
    left.push_str(&lines[at.min(lines.len())..].concat());
    (left, cut)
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

/// The day a writer means: a real day, or so many days from `today`, as `90d`.
pub fn day_of(text: &str, today: &str) -> Option<String> {
    if is_date(text) {
        return Some(text.to_owned());
    }
    let count = text.strip_suffix('d')?;
    if !count.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let days = count.parse::<i64>().ok().filter(|days| *days > 0)?;
    let days = Span::new().try_days(days).ok()?;
    let day = (today.parse::<Date>().ok()?).checked_add(days).ok()?;
    Some(day.to_string())
}

pub fn today() -> String {
    Timestamp::now().to_zoned(TimeZone::UTC).date().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_holds_until_a_day_or_for_some_days() {
        let day = |text| day_of(text, "2028-02-28");
        assert_eq!(day("2031-02-03").as_deref(), Some("2031-02-03"));
        assert_eq!(day("2d").as_deref(), Some("2028-03-01"));
        for wrong in [
            "",
            "d",
            "0d",
            "-1d",
            "+1d",
            "9",
            "2031-02-30",
            "99999999d",
            "9999999d",
        ] {
            assert_eq!(day(wrong), None, "{wrong}");
        }
    }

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
            // A heading ends a paragraph also with no blank line between.
            (format!("{mark}old\n## B\n{mark}old\n\n## C"), &["## C"][..]),
            (format!("{mark}old\n## B\nb"), &["## B\nb"][..]),
            // Of two markers the last one counts, and takes the first along.
            (
                format!("{mark}\n<!-- expires: 2999-01-01 -->\nholds"),
                &["<!-- expires: 2024-01-01 -->\n\n<!-- expires: 2999-01-01 -->\nholds"][..],
            ),
            (
                format!("## B\n{mark}<!-- expires: 2999-01-01 -->\nholds"),
                &["## B\n<!-- expires: 2024-01-01 -->\n<!-- expires: 2999-01-01 -->\nholds"][..],
            ),
            (format!("A\n\n{mark}\n{mark}old\n\nB"), &["A\n", "\nB"][..]),
            // A section's own marker is no marker of its first paragraph.
            (
                format!("## B\n<!-- expires: 2999-01-01 -->\n\n{mark}old\n\nholds"),
                &["## B\n<!-- expires: 2999-01-01 -->\n", "\nholds"][..],
            ),
            // What stands above the next heading stays with that.
            (
                format!("## old\n{mark}old\n\n<!-- expires: 2999-01-01 -->\n\n## B\nb"),
                &["<!-- expires: 2999-01-01 -->\n\n## B\nb"][..],
            ),
            // A section stays while a part of it holds.
            (
                format!("## A\n{mark}a\n\n<!-- expires: 2999-01-01 -->\nholds\n\n{mark}old"),
                &["## A\n<!-- expires: 2024-01-01 -->\na\n\n<!-- expires: 2999-01-01 -->\nholds\n"]
                    [..],
            ),
            // What code holds is no heading, and its blank lines end nothing.
            (
                format!("## old\n{mark}~~~\n## a\n\n~~~\nold\n\n## B"),
                &["## B"][..],
            ),
            (format!("{mark}~~~\nold\n\nold\n~~~\n\nB"), &["\nB"][..]),
            // Backticks in a line open no block of code.
            (
                format!("## old\n{mark}```ls``` old\n\n## B\nb"),
                &["## B\nb"][..],
            ),
            (
                format!("- ```sh\n  a\n  ```\n\n{mark}old\n\n## B"),
                &["- ```sh\n  a\n  ```\n", "\n## B"][..],
            ),
            // It is no longer than its item.
            (format!("{mark}- old\n  old\n- b"), &["- b"][..]),
            (
                format!("- a\n  {mark}  - old\n    old\n- b"),
                &["- a", "- b"][..],
            ),
            (format!("- a\n\n  {mark}  old\n- b"), &["- a\n", "- b"][..]),
            // A part's own marker is not the next section's.
            (
                format!("## old\n{mark}old\n\n### old\n{mark}\n## B\nb"),
                &["## B\nb"][..],
            ),
            (
                format!("## A\n{mark}a\n\n### A\n<!-- expires: 2999-01-01 -->\n\n## B"),
                &["## A\n<!-- expires: 2024-01-01 -->\na\n\n\
                   ### A\n<!-- expires: 2999-01-01 -->\n\n## B"][..],
            ),
            // Nor past the item that it is itself in.
            (
                format!("- a\n  {mark}\nB"),
                &["- a\n  <!-- expires: 2024-01-01 -->\n\nB"][..],
            ),
            (
                format!("- a\n  {mark}- b"),
                &["- a\n  <!-- expires: 2024-01-01 -->\n- b"][..],
            ),
            (
                format!("- a\n  {mark}\n## B\n\nb"),
                &["- a\n  <!-- expires: 2024-01-01 -->\n\n## B\n\nb"][..],
            ),
            // A marker above a section holds it too.
            (
                format!("<!-- expires: 2999-01-01 -->\n## A\n{mark}## B"),
                &["<!-- expires: 2999-01-01 -->\n## A\n<!-- expires: 2024-01-01 -->\n## B"][..],
            ),
            // A rule under a list makes no heading of it.
            (
                format!("## old\n{mark}- a\n  b\n---\nmore\n\n## B"),
                &["## B"][..],
            ),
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
    fn cutting_a_part_out_leaves_every_other_line_as_it_was() {
        let mark = "<!-- expires: 2024-01-01 -->";
        let body = format!(
            "A\r\n\r\n{mark}\r\nold one\r\n\r\nB\r\n~~~\r\n{mark}\r\n~~~\r\n\
             {mark}\r\nold two\r\n## C\r\n{mark}\r\nold three"
        );
        let (left, cut) = cut(&body, &past(&body, "2024-01-02"));
        assert_eq!(left, format!("A\r\n\r\nB\r\n~~~\r\n{mark}\r\n~~~\r\n"));
        assert_eq!(cut, ["old one", "old two", "## C\r\nold three"]);
    }

    #[test]
    fn a_rule_that_stood_under_a_cut_part_makes_no_heading() {
        let body = "Intro\n<!-- expires: 2024-01-01 -->\n- old\n---\nB";
        let (left, _) = cut(body, &past(body, "2024-01-02"));
        assert_eq!(left, "Intro\n\n---\nB");
    }

    #[test]
    fn a_marker_that_marks_nothing_is_an_error() {
        let mark = "<!-- expires: 2024-01-01 -->";
        for body in [
            format!("> {mark}\n> old"),
            format!("- {mark}\n  old"),
            format!("- old {mark}"),
            format!("<details>\n{mark}\nold\n</details>"),
        ] {
            let (parts, errors) = parts(&body);
            assert_eq!((parts.len(), errors.len()), (0, 1), "{body}\n{errors:?}");
            assert_eq!(past(&body, "2024-01-02"), [], "{body}");
        }
        for body in [
            format!("Put `{mark}` above it."),
            format!("<pre>\n{mark}\n</pre>"),
        ] {
            assert_eq!(parts(&body), (vec![], vec![]), "{body}");
        }
        assert_eq!(parts("<!-- Expires: 2024-01-01 -->\nold").0.len(), 1);
    }

    /// Pages of any lines at all: nothing is lost, and with no part marked as past
    /// nothing is taken.
    #[test]
    fn whatever_a_page_holds_no_line_of_it_is_lost() {
        let (past_day, later) = (
            "<!-- expires: 2024-01-01 -->",
            "<!-- expires: 2999-01-01 -->",
        );
        let kinds = [
            "",
            "",
            "",
            past_day,
            past_day,
            later,
            "# a",
            "## b",
            "### c",
            "- d",
            "  - e",
            "  f",
            "1. g",
            "> h",
            "```",
            "~~~",
            "```i``` j",
            "- ```",
            "  ```",
            "---",
            "===",
            "k",
            "l é",
            "<!--",
            "-->",
            "    m",
            "<div>",
            "| n |",
            "  <!-- expires: 2024-01-01 -->",
        ];
        let mut seed = 7_u64;
        let mut below = |most: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % most as u64) as usize
        };
        for _ in 0..20_000 {
            let count = 1 + below(14);
            let picked: Vec<&str> = (0..count).map(|_| kinds[below(kinds.len())]).collect();
            let end = ["\n", "\r\n"][below(2)];
            let body = picked.join(end) + ["", end][below(2)];
            let found = past(&body, "2024-01-02");
            let mut last = 0;
            for part in &found {
                assert!(last <= part.lines.start, "{body}\n{found:?}");
                assert!(part.lines.start < part.lines.end, "{body}\n{found:?}");
                last = part.lines.end;
            }
            let (left, cut) = cut(&body, &found);
            assert_eq!(cut.len(), found.len());
            let words = |text: &str| -> Vec<String> {
                let is_told = |line: &&str| !line.trim().is_empty() && !line.contains("expires:");
                let mut words: Vec<_> = (text.lines().filter(is_told))
                    .map(|line| line.trim_end().to_owned())
                    .collect();
                words.sort();
                words
            };
            let after = format!("{left}\n{}", cut.join("\n"));
            assert_eq!(words(&body), words(&after), "{body}\n{found:?}");
            if !body.contains(past_day) {
                assert_eq!((left.as_str(), found.len()), (body.as_str(), 0));
            }
        }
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
