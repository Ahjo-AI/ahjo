//! The options of the menu a screen asks with, each with the keys that choose
//! it. What a caller is told and what is pressed for it both come from
//! [`choices`], so a number never chooses another option than the one told.

use super::{
    MARK_WITHIN, clip, is_below_numbered, marked_option, option_text, unframe, unnumbered_menu,
};

/// One option of a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// Its own number, or in a menu whose options carry none, its place from
    /// the top.
    pub number: usize,
    pub text: String,
    /// What chooses it: its digit, or the arrows from the marked option to
    /// it, then Enter.
    pub keys: Vec<u8>,
}

/// What a menu offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    /// Its options that a number chooses for sure; none when the screen does
    /// not say where one option ends and the next begins.
    pub told: Vec<Choice>,
    /// Why there are options that `told` leaves out, if there may be any.
    pub left_out: Option<&'static str>,
}

impl Choices {
    fn unsure() -> Choices {
        Choices {
            told: Vec::new(),
            left_out: Some("The screen does not show for sure where each option begins."),
        }
    }
}

/// The options of the menu at the bottom of `rows`; `None` when it shows no
/// menu.
pub fn choices<'a>(rows: impl IntoIterator<Item = &'a str>) -> Option<Choices> {
    let rows: Vec<&str> = rows.into_iter().map(str::trim_end).collect();
    match unnumbered_menu(&rows).filter(|menu| is_below_numbered(&rows, menu)) {
        Some(menu) => {
            let options = &rows[menu.first..menu.first + menu.count];
            let above = menu.first.checked_sub(1).map(|i| rows[i]);
            Some(unnumbered(options, menu.marked, above).unwrap_or_else(Choices::unsure))
        }
        None => numbered(&rows),
    }
}

/// The options of a menu without numbers, drawn in `rows` with the row
/// `marked` chosen; `None` if options may be out of sight above, or there are
/// more than two rows: one of them may go on with the option above it, which
/// nothing on the screen tells from an option of its own. Nor is a row with a
/// number one of these: it is another menu's, with the mark on a row below it
/// that has none.
fn unnumbered(rows: &[&str], marked: usize, above: Option<&str>) -> Option<Choices> {
    // A list that scrolls says so in the row above, and at the screen's top
    // nothing says that it does not.
    let is_numbered = |row: &&str| option_text(row.trim_start()).is_some();
    if rows.len() != 2 || rows.iter().any(is_numbered) || above?.contains(['↑', '⋮', '…']) {
        return None;
    }
    let told = rows.iter().enumerate().map(|(i, row)| {
        let row = row.trim_start();
        let arrow: &[u8] = if i > marked { b"\x1b[B" } else { b"\x1b[A" };
        let mut keys = arrow.repeat(i.abs_diff(marked));
        keys.push(b'\r');
        Choice {
            number: i + 1,
            text: clip(words(row.strip_prefix(['>', '❯', '›']).unwrap_or(row))),
            keys,
        }
    });
    Some(Choices {
        told: told.collect(),
        left_out: None,
    })
}

/// A row that begins a numbered option.
struct Numbered {
    number: usize,
    /// The columns its number starts and ends at.
    from: usize,
    to: usize,
    text: String,
}

/// The options of a menu that numbers them, around the marked one: those
/// whose numbers stand where its number does, one after another.
fn numbered(rows: &[&str]) -> Option<Choices> {
    // A box's borders take their columns and say nothing.
    let rows: Vec<String> = (rows.iter())
        .map(|row| row.replace(['│', '┃', '║'], " ").trim_end().to_owned())
        .collect();
    let drawn = (0..rows.len())
        .rev()
        .filter(|&i| !unframe(&rows[i]).is_empty());
    let marked = drawn
        .take(MARK_WITHIN)
        .find(|&i| marked_option(unframe(&rows[i])))?;
    let chosen = option(&rows[marked])?;
    let aligned = |row: &str| {
        option(row).filter(|option| option.from == chosen.from || option.to == chosen.to)
    };
    // Rows of an option after its first stand further in than its number.
    // A divider may set the last option apart.
    let goes_on = |row: &str| indent(row) > chosen.from || row.trim_matches([' ', '─']).is_empty();
    // Claude Code's question that takes several answers: a number ticks its
    // option, and a row right below the last, with no number, goes on.
    let is_ticked = ["[ ]", "[✔]"]
        .iter()
        .any(|tick| chosen.text.starts_with(tick));
    let label = chosen.to + 2;
    let mut starts = vec![marked];
    let mut top = chosen.number;
    for i in (0..marked).rev() {
        if top == 1 {
            break;
        }
        match aligned(&rows[i]) {
            Some(above) if above.number + 1 == top => {
                starts.insert(0, i);
                top = above.number;
            }
            Some(_) => return Some(Choices::unsure()),
            None if goes_on(&rows[i]) => {}
            None => break,
        }
    }
    let mut last = chosen.number;
    let mut end = marked + 1;
    for (i, row) in rows.iter().enumerate().skip(marked + 1) {
        match aligned(row) {
            Some(below) if below.number == last + 1 => {
                starts.push(i);
                last = below.number;
            }
            Some(_) => return Some(Choices::unsure()),
            None if goes_on(row) => {}
            None => break,
        }
        end = i + 1;
    }
    let ends = starts.iter().copied().skip(1).chain([end]);
    let told = starts.iter().copied().zip(ends).filter_map(|(from, to)| {
        let begun = option(&rows[from])?;
        let more = (rows[from + 1..to].iter())
            .take_while(|row| !row.trim_matches([' ', '─']).is_empty())
            .take_while(|row| !is_ticked || indent(row) > label);
        let text = more.fold(begun.text, |text, row| format!("{text} {}", words(row)));
        Some(Choice {
            number: begun.number,
            text: clip(text),
            keys: begun.number.to_string().into_bytes(),
        })
    });
    Some(Choices {
        // The menu takes the first digit it gets.
        told: told.filter(|choice| choice.number < 10).collect(),
        left_out: match (top > 1, last > 9) {
            _ if is_ticked => Some(
                "A number only ticks its option or takes the tick away; the row that goes on, \
                 below them, has no number.",
            ),
            (true, true) => Some(
                "The options before these are out of sight, and those from 10 on have no key of \
                 their own.",
            ),
            (true, false) => Some("The options before these are out of sight."),
            (false, true) => Some("The options from 10 on have no key of their own."),
            (false, false) => None,
        },
    })
}

fn option(row: &str) -> Option<Numbered> {
    let marked = row.trim_start();
    let text = option_text(marked)?;
    let digits = (marked.strip_prefix(['❯', '›']).unwrap_or(marked)).trim_start();
    let number = digits.split_once('.')?.0;
    let from = row.chars().count() - digits.chars().count();
    Some(Numbered {
        number: number.parse().ok()?,
        from,
        to: from + number.len(),
        text: words(text),
    })
}

fn indent(row: &str) -> usize {
    row.chars().take_while(|c| *c == ' ').count()
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(name: &str) -> Choices {
        let path = format!(
            "{}/tests/fixtures/waiting/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        choices(text.lines()).unwrap_or_else(|| panic!("{name} shows no menu"))
    }

    fn texts(choices: &Choices) -> Vec<(usize, &str)> {
        let of = choices.told.iter();
        of.map(|choice| (choice.number, choice.text.as_str()))
            .collect()
    }

    fn keys(choices: &Choices) -> Vec<&[u8]> {
        choices.told.iter().map(|c| c.keys.as_slice()).collect()
    }

    #[test]
    fn a_menus_options_are_told_with_the_keys_that_choose_each() {
        let (yes, no) = ("Yes, I trust this folder", "No, exit");
        let numbered = told("claude-trust.txt");
        assert_eq!(texts(&numbered), [(1, yes), (2, no)]);
        assert_eq!(keys(&numbered), [b"1", b"2"]);
        let unnumbered = told("claude-trust-unnumbered.txt");
        assert_eq!(texts(&unnumbered), [(1, no), (2, yes)]);
        assert_eq!(keys(&unnumbered), [&b"\r"[..], b"\x1b[B\r"]);
        // The first is drawn over two rows.
        let update = told("codex-update.txt");
        assert!(
            update.told[0].text.ends_with("eval \"$s\"'`)"),
            "{update:?}"
        );
        let rest = [(2, "Skip"), (3, "Skip until next version")];
        assert_eq!(texts(&update)[1..], rest);
        assert_eq!(choices(["$ ls", "a  b"]), None);
    }

    /// A row of an option that goes on stands where an option would, so with
    /// three rows nobody can tell, and no number is given.
    #[test]
    fn a_menu_without_numbers_is_numbered_only_with_two_rows() {
        let footer = " Enter to confirm · Esc to cancel";
        let wrapped = [
            "Trust this folder?",
            "",
            " ❯ Yes, and trust",
            "   Documents and below",
            "   No, exit",
            "",
            footer,
        ];
        assert_eq!(choices(wrapped), Some(Choices::unsure()));
        assert_eq!(told("unnumbered-wrapped.txt"), Choices::unsure());
    }

    /// Claude Code 2.1.358's own question, as captured.
    #[test]
    fn claude_codes_question_is_told_with_its_last_option() {
        let menu = told("claude-ask.txt");
        let options = [
            (1, "Green Like moss"),
            (2, "Blue Like the sea"),
            (3, "Red Like autumn"),
            (4, "Type something else"),
        ];
        assert_eq!(texts(&menu), options);
        assert_eq!(menu.left_out, None);
    }

    /// One that takes several answers ends in a row without a number, which
    /// is said to be left out and is no part of the option above it.
    #[test]
    fn a_question_that_takes_several_answers_says_what_has_no_number() {
        let menu = told("claude-ask-several.txt");
        let last = (4, "[ ] Type something else");
        assert_eq!(texts(&menu).last(), Some(&last));
        assert_eq!(menu.told[0].text, "[✔] Seal A seal that lives near water");
        assert!(menu.left_out.unwrap().contains("has no number"));
        // With the mark on that row, the option above it is not number 1.
        assert_eq!(told("claude-ask-several-next.txt"), Choices::unsure());
    }

    #[test]
    fn an_option_below_a_divider_is_told() {
        let rows = |marked: usize| {
            let mark = |n: usize| if n == marked { "❯" } else { " " };
            [
                "Which one?".to_owned(),
                format!("{} 1. Cabin", mark(1)),
                format!("{} 2. Tent", mark(2)),
                "─────────────".to_owned(),
                format!("{} 3. Chat about this", mark(3)),
                String::new(),
                "Enter to select · Esc to cancel".to_owned(),
            ]
        };
        for marked in 1..=3 {
            let rows = rows(marked);
            let menu = choices(rows.iter().map(String::as_str)).unwrap();
            let options = [(1, "Cabin"), (2, "Tent"), (3, "Chat about this")];
            assert_eq!(texts(&menu), options, "{marked}");
        }
    }

    #[test]
    fn options_out_of_sight_are_said_to_be_missing() {
        let menu = told("numbered-scrolled.txt");
        assert_eq!(texts(&menu), [(3, "Sonnet"), (4, "Haiku"), (5, "Other")]);
        assert!(menu.left_out.unwrap().contains("out of sight"));
        // Without numbers, no place from the top can be told.
        let footer = " Enter to confirm · Esc to cancel";
        let rows = ["   Sonnet", " ❯ Haiku", "", footer];
        assert_eq!(choices(rows), Some(Choices::unsure()));
        let rows = [" ↑ 2 more", "   Sonnet", " ❯ Haiku", "", footer];
        assert_eq!(choices(rows), Some(Choices::unsure()));
    }

    #[test]
    fn a_number_inside_an_options_text_is_no_option() {
        let menu = told("numbered-nested.txt");
        let first = "Run both steps: 1. build the app 2. delete the old one";
        assert_eq!(texts(&menu), [(1, first), (2, "Only build"), (3, "No")]);
        assert_eq!(menu.left_out, None);
    }

    /// The menu takes `1` of a `10` as its first option.
    #[test]
    fn an_option_from_ten_on_is_not_offered_by_number() {
        let menu = told("numbered-ten.txt");
        let numbers: Vec<usize> = menu.told.iter().map(|choice| choice.number).collect();
        assert_eq!(numbers, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert!(menu.left_out.unwrap().contains("from 10 on"));
    }

    #[test]
    fn a_boxed_menus_options_are_read_inside_its_borders() {
        let rows = [
            "╭──────────────────────────╮",
            "│ Do you want to proceed?  │",
            "│ ❯ 1. Yes                 │",
            "│   2. No                  │",
            "╰──────────────────────────╯",
        ];
        let menu = choices(rows).unwrap();
        assert_eq!(texts(&menu), [(1, "Yes"), (2, "No")]);
    }
}
