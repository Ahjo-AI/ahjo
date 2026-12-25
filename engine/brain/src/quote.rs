//! Whether a page says what somebody quotes from it, and may be cited for
//! it: the words as they are written, on a page that is placed and holds
//! today.

use std::sync::Arc;

use ahjo_core::Error;

use crate::{Brain, Page, expiry, front};

/// The fewest letters that are a quote and not a word found anywhere.
const FEWEST: usize = 12;

/// Why a quote is no source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotSaid {
    NoPage,
    /// Its file does not read now.
    Unreadable,
    /// The page does not have these words.
    OtherWords,
    /// Too few words to tell what the page says.
    TooShort,
    /// The page, or its part with these words, no longer holds.
    Past,
    /// The page is in the inbox: nobody has taken it in.
    Unplaced,
}

impl Brain {
    /// The page that `name` means, if it can be cited for `quote`.
    pub fn quoted(&self, name: &str, quote: &str) -> Result<Result<Arc<Page>, NotSaid>, Error> {
        let (now, page, text) = match self.text(name) {
            Err(error) if error.code == "unknown_page" => return Ok(Err(NotSaid::NoPage)),
            Err(error) if error.code == "unreadable_page" => return Ok(Err(NotSaid::Unreadable)),
            read => read?,
        };
        let today = expiry::today();
        let is_past = page.is_archived || page.expires.as_ref().is_some_and(|day| *day < today);
        Ok(if now.policy.is_inbox(&page.path) {
            Err(NotSaid::Unplaced)
        } else if is_past {
            Err(NotSaid::Past)
        } else {
            says(&text, quote, &today).map(|()| page)
        })
    }
}

pub(crate) fn says(text: &str, quote: &str, today: &str) -> Result<(), NotSaid> {
    let quote = plain(quote);
    if quote
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .count()
        < FEWEST
    {
        return Err(NotSaid::TooShort);
    }
    let split = front::split(text);
    // No quote runs from the front matter into the body, nor over a part that
    // no longer holds.
    let holding = expiry::holding(split.body, today);
    let mut current = std::iter::once(split.front).chain(holding.iter().map(String::as_str));
    if current.any(|part| has(&plain(part), &quote)) {
        Ok(())
    } else if has(&plain(split.body), &quote) {
        Err(NotSaid::Past)
    } else {
        Err(NotSaid::OtherWords)
    }
}

/// Whether `text` has `quote` as whole words and whole numbers.
pub(crate) fn has(text: &str, quote: &str) -> bool {
    let inside = |letter: Option<char>| {
        letter.is_some_and(|letter| letter.is_alphanumeric() || letter == '_')
    };
    text.match_indices(quote).any(|(at, _)| {
        let (before, after) = (&text[..at], &text[at + quote.len()..]);
        let is_cut = inside(before.chars().next_back()) && inside(quote.chars().next())
            || inside(after.chars().next()) && inside(quote.chars().next_back());
        !is_cut && !cuts_a_number(before, quote, after)
    })
}

/// Whether `quote` begins or ends inside a number, or leaves out what is
/// written against one: a sign, a currency, a percent.
fn cuts_a_number(before: &str, quote: &str, after: &str) -> bool {
    let is_digit = |letter: Option<char>| letter.is_some_and(|letter| letter.is_ascii_digit());
    let is_currency = |letter: char| "€$£¥¢".contains(letter);
    let is_sign = |letter: char| "-+~\u{2212}\u{b1}".contains(letter);
    let is_point = |letter: char| ".,:/-\u{2013}\u{2014}'".contains(letter);
    // The quote has the point of a number, and the text its other side.
    let mut first = quote.chars();
    let is_after_point = first.next().is_some_and(is_point)
        && is_digit(first.next())
        && is_digit(before.chars().next_back());
    let mut last = quote.chars().rev();
    let is_before_point = last.next().is_some_and(is_point)
        && is_digit(last.next())
        && is_digit(after.chars().next());
    // It has the currency, and the text a sign before that.
    let is_unsigned = quote.starts_with(is_currency) && before.ends_with(is_sign);
    if is_after_point || is_before_point || is_unsigned {
        return true;
    }
    is_digit(quote.chars().next()) && is_cut_before(before, quote)
        || is_digit(quote.chars().next_back()) && is_cut_after(quote, after)
}

fn digits(letters: impl Iterator<Item = char>) -> usize {
    letters.take_while(char::is_ascii_digit).count()
}

/// Whether the number that `quote` begins with began in `before`.
fn is_cut_before(before: &str, quote: &str) -> bool {
    let ends_in_digit = |text: &str| text.ends_with(|letter: char| letter.is_ascii_digit());
    let Some(against) = before.chars().next_back() else {
        return false;
    };
    let rest = &before[..before.len() - against.len_utf8()];
    match against {
        ' ' => {
            // In 1 500 the space is the number's own; in 2020 400 it is not.
            let is_group =
                digits(quote.chars()) == 3 && (1..=3).contains(&digits(rest.chars().rev()));
            // The currency of a number before it, as in 5 € 20, is not its.
            let is_priced = (rest.strip_suffix(['€', '$', '£', '¥']))
                .is_some_and(|rest| !ends_in_digit(rest.trim_end()));
            let is_range = (rest.strip_suffix(['-', '\u{2013}']))
                .is_some_and(|rest| rest.ends_with(' ') && ends_in_digit(rest.trim_end()));
            is_group || is_priced || is_range || rest.ends_with(['<', '\u{2264}', '\u{2265}'])
        }
        '.' | ',' | ':' | '/' | '\'' | '\u{2014}' => ends_in_digit(rest),
        letter => !"([{\"|;=#".contains(letter),
    }
}

/// Whether the number that `quote` ends with goes on in `after`.
fn is_cut_after(quote: &str, after: &str) -> bool {
    let starts_with_digit = |text: &str| text.starts_with(|letter: char| letter.is_ascii_digit());
    let currency = ['€', '$', '£', '¥', '¢'];
    let share = ['%', '\u{2030}', '\u{b0}', '\u{2103}', '\u{2109}'];
    let Some(against) = after.chars().next() else {
        return false;
    };
    let rest = &after[against.len_utf8()..];
    match against {
        ' ' => {
            let is_group = digits(quote.chars().rev()) <= 3 && digits(rest.chars()) == 3;
            // The currency of a number after it, as in 2020 €5, is not its.
            let is_priced =
                (rest.strip_prefix(currency)).is_some_and(|rest| !starts_with_digit(rest));
            let is_range = (rest.strip_prefix("- "))
                .or_else(|| rest.strip_prefix("\u{2013} "))
                .is_some_and(|rest| starts_with_digit(rest.trim_start_matches(currency)));
            is_group || is_priced || is_range || rest.starts_with(share)
        }
        '.' | ',' | ':' | '/' | '\'' | '-' | '\u{2013}' | '\u{2014}' | '*' => {
            starts_with_digit(rest.trim_start_matches(currency))
        }
        '\u{d7}' | '^' | '+' => true,
        letter => currency.contains(&letter) || share.contains(&letter),
    }
}

/// `text` as it reads: one space between words however its lines are broken,
/// and without the marks that a reader leaves out when they copy it.
/// Everything that carries meaning stays, a minus sign too.
pub(crate) fn plain(text: &str) -> String {
    let lines = text.lines().map(|line| {
        let line = line.trim_start();
        line.trim_start_matches(['>', '#']).trim_start()
    });
    let mut plain = String::with_capacity(text.len());
    for word in lines.flat_map(str::split_whitespace) {
        let from = plain.len();
        unmarked(word, &mut plain);
        if plain.len() > from {
            plain.push(' ');
        }
    }
    plain.truncate(plain.trim_end().len());
    plain
}

/// Adds `word` to `plain` without the marks of a link to a page, of code and
/// of emphasis. A `*` or `_` with a letter on both sides, as in `a*b`, with
/// none, or before a bracket is the text's own.
fn unmarked(word: &str, plain: &mut String) {
    let word = word.replace("[[", "").replace("]]", "").replace('`', "");
    let is_mark = |letter: char| matches!(letter, '*' | '_');
    let mut before = None;
    let mut rest = word.as_str();
    while let Some(letter) = rest.chars().next() {
        let run = match is_mark(letter) {
            true => rest.find(|other| !is_mark(other)).unwrap_or(rest.len()),
            false => letter.len_utf8(),
        };
        let after = rest[run..].chars().next();
        let is_word = |letter: Option<char>| {
            letter.is_some_and(|letter| letter.is_alphanumeric() || "€$£%~+-".contains(letter))
        };
        // Of a sign with a marked number after it the mark is no part.
        let is_signed = before.is_some_and(|sign| "~+-".contains(sign)) && is_word(after);
        let is_own = is_word(before) == is_word(after) && !is_signed || after == Some('(');
        match letter {
            _ if is_mark(letter) && !is_own => {}
            '\u{2018}' | '\u{2019}' => plain.push('\''),
            '\u{201c}' | '\u{201d}' => plain.push('"'),
            _ => plain.push_str(&rest[..run]),
        }
        before = rest[..run].chars().next_back();
        rest = &rest[run..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "---\nsummary: How the harbour floods\n---\n# Tides\n\n\
        The harbour floods **twice** a\nday, and the [[sluice]] isn\u{2019}t shut.\n\n\
        <!-- expires: 2020-01-01 -->\nThe old pump runs every night.\n\n\
        The sale brought 1.5 million euros in 1 500 days, up **€5** or 12% on 2020-2024.\n\n\
        Prices rose by about 12 % and fell by -€3 a day.\n\n\
        It was -4 degrees at the worst. Set production_key to a*b, _never_ \
        `more`.\n";

    #[track_caller]
    fn quoted(quote: &str) -> Result<(), NotSaid> {
        says(PAGE, quote, "2026-01-01")
    }

    #[test]
    fn a_quote_is_the_pages_own_words_however_its_lines_and_marks_are() {
        for good in [
            "The harbour floods **twice** a day",
            "harbour floods twice a day, and the sluice isn't shut.",
            "How the harbour floods",
            "was -4 degrees at the worst",
            "Set production_key to a*b, never more.",
            "Prices rose by about 12 % and fell by -€3 a day",
            "production_key to a*b, _never_ `more`",
            "1.5 million euros in 1 500 days, up €5 or 12% on",
        ] {
            assert_eq!(quoted(good), Ok(()), "{good}");
        }
        for other in [
            "The harbour floods once a day",
            "was 4 degrees at the worst",
            "4 degrees at the worst",
            "5 million euros in 1 500 days",
            "500 days, up €5 or 12% on",
            "The sale brought 1",
            "The sale brought 1.",
            ".5 million euros in 1 500 days",
            "Prices rose by about 12",
            "€3 a day. It was -4 degrees",
            "million euros in 1",
            "5 or 12% on 2020-2024",
            "1 500 days, up €5 or 12",
            "days, up €5 or 12% on 2020",
            "arbour floods twice a day",
            "How the harbour floods Tides",
            "Set productionkey to a*b",
            "Set production_key to ab",
            "It was -4 degrees at the worst. Set production",
            // What is between them no longer holds.
            "and the sluice isn't shut. It was -4 degrees",
        ] {
            assert_eq!(quoted(other), Err(NotSaid::OtherWords), "{other}");
        }
        assert_eq!(quoted("the harbour"), Err(NotSaid::TooShort));
        let past = quoted("The old pump runs every night.");
        assert_eq!(past, Err(NotSaid::Past));
    }
    #[test]
    fn a_number_is_quoted_whole_and_its_neighbours_are_not_part_of_it() {
        for (text, good) in [
            (
                "# The harbour in 2020\n\n€5 million was spent on it.",
                "The harbour in 2020",
            ),
            (
                "The bread costs 5 € 20 people bought it",
                "20 people bought it",
            ),
            (
                "In May 2020 400 ships came to harbour",
                "400 ships came to harbour",
            ),
            (
                "In the month of May 2020 400 ships came",
                "In the month of May 2020",
            ),
            ("They wrote **C++** in the harbour", "C++ in the harbour"),
            ("- €5 million in the year", "€5 million in the year"),
        ] {
            assert_eq!(says(text, good, "2026-01-01"), Ok(()), "{good}");
        }
        for (text, cut) in [
            (
                "It lost -**€5 million** in the year",
                "€5 million in the year",
            ),
            ("The harbour paid 1'500 euros", "The harbour paid 1"),
            ("The harbour paid 1\u{2019}500 euros", "500 euros"),
            ("The harbour paid 10-€20 a day", "The harbour paid 10"),
            ("Harbour works 2019\u{2014}2024", "Harbour works 2019"),
            ("Harbour works 2019 - 2024", "Harbour works 2019"),
            ("From 2019 - 2024 the harbour", "2024 the harbour"),
            ("The harbour paid € 5 million", "5 million"),
            ("The harbour paid 5¥ a day", "The harbour paid 5"),
            ("The harbour paid 5\u{d7}10 euros", "The harbour paid 5"),
            ("Harbour ships < 5 million tons", "5 million tons"),
        ] {
            assert!(!has(&plain(text), &plain(cut)), "{cut}");
        }
    }
}
