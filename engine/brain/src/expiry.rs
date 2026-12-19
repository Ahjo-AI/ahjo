//! Dates after which a page, or a part of one, no longer holds: `expires:`
//! in the front matter, or `<!-- expires: YYYY-MM-DD -->` on a line of its
//! own above a paragraph, a list item or, under a heading, its section. The
//! day itself still holds, and days are UTC's.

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

/// The marked parts of `body`, and what is wrong with its markers. A marker
/// inside code or a longer comment is an example.
pub fn parts(body: &str) -> (Vec<Part>, Vec<String>) {
    static FENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}(`{3,}|~{3,})(.*)$").unwrap());
    static MARKER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}<!--\s*expires\b").unwrap());
    static DATED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}<!--\s*expires:\s*(\S+)\s*-->[ \t]*$").unwrap());
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ {0,3}<!--").unwrap());
    let (mut parts, mut errors) = (Vec::new(), Vec::new());
    let mut fence: Option<&str> = None;
    let mut is_comment = false;
    for (at, line) in body.lines().enumerate() {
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
        } else if is_comment {
            is_comment = !line.contains("-->");
        } else if let Some((mark, _)) = mark {
            fence = Some(mark);
        } else if MARKER.is_match(line) {
            match DATED.captures(line).filter(|found| is_date(&found[1])) {
                Some(found) => parts.push(Part {
                    line: at,
                    until: found[1].to_owned(),
                }),
                None => errors.push(format!(
                    "body line {}: expiry marker needs a valid YYYY-MM-DD date",
                    at + 1
                )),
            }
        } else if COMMENT.is_match(line) {
            is_comment = !line.contains("-->");
        }
    }
    (parts, errors)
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
