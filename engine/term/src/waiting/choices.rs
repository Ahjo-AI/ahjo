//! The options of the menu a screen asks with, each with the keys that choose
//! it. What a caller is told and what is pressed for it both come from
//! [`choices`], so a number never chooses another option than the one told.

use super::{
    MARK_WITHIN, clip, is_below_numbered, marked_option, option_text, unframe, unnumbered_menu,
};

/// How many columns a program may leave free at a row's end and still have
/// wrapped there: its own padding and a box's.
const PADDING: usize = 4;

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

/// The options of the menu at the bottom of `rows`, the screen of a pane
/// `cols` wide; `None` when it shows no menu.
pub fn choices<'a>(rows: impl IntoIterator<Item = &'a str>, cols: usize) -> Option<Choices> {
    let rows: Vec<&str> = rows.into_iter().map(str::trim_end).collect();
    match unnumbered_menu(&rows).filter(|menu| is_below_numbered(&rows, menu)) {
        Some(menu) => {
            let options = &rows[menu.first..menu.first + menu.count];
            let above = menu.first.checked_sub(1).map(|i| rows[i]);
            Some(unnumbered(options, menu.marked, above, cols).unwrap_or_else(Choices::unsure))
        }
        None => numbered(&rows),
    }
}

/// The options of a menu without numbers, drawn in `rows` with the row
/// `marked` chosen; `None` if a row may as well go on with the option above
/// it, or options may be out of sight above.
fn unnumbered(rows: &[&str], marked: usize, above: Option<&str>, cols: usize) -> Option<Choices> {
    // A list that scrolls says so in the row above, and at the screen's top
    // nothing says that it does not.
    if above?.contains(['↑', '⋮', '…']) {
        return None;
    }
    let text = |row: &str| -> String {
        let row = row.trim_start();
        words(row.strip_prefix(['>', '❯', '›']).unwrap_or(row))
    };
    let is_lower = |text: &str| text.starts_with(char::is_lowercase);
    let first = text(rows[0]);
    let lower = is_lower(&first);
    let mut options = vec![first];
    let mut chosen = 0;
    for (i, pair) in rows.windows(2).enumerate() {
        let next = text(pair[1]);
        let word = next.split(' ').next().unwrap_or_default();
        // The program would have put the word on the row above, had it gone on.
        let fits = width(pair[0]) % cols.max(1) + 1 + width(word) + PADDING <= cols;
        if i + 1 == marked {
            chosen = options.len();
            options.push(next);
        } else if fits && is_lower(&next) == lower {
            options.push(next);
        } else if !fits && is_lower(&next) && !lower {
            let on = options.last_mut()?;
            *on = format!("{on} {next}");
        } else {
            return None;
        }
    }
    let told = options.into_iter().enumerate().map(|(i, text)| {
        let arrow: &[u8] = if i > chosen { b"\x1b[B" } else { b"\x1b[A" };
        let mut keys = arrow.repeat(i.abs_diff(chosen));
        keys.push(b'\r');
        Choice {
            number: i + 1,
            text: clip(text),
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
    let goes_on = |row: &str| row.is_empty() || indent(row) > chosen.from;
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
        let more = rows[from + 1..to].iter().take_while(|row| !row.is_empty());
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

/// The columns `text` takes, counting a wide character's two.
fn width(text: &str) -> usize {
    text.chars()
        .map(|c| {
            if c >= '\u{1100}' && !('\u{2000}'..='\u{2e7f}').contains(&c) {
                2
            } else {
                1
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(name: &str, cols: usize) -> Choices {
        let path = format!(
            "{}/tests/fixtures/waiting/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        choices(text.lines(), cols).unwrap_or_else(|| panic!("{name} shows no menu"))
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
        let numbered = told("claude-trust.txt", 120);
        assert_eq!(texts(&numbered), [(1, yes), (2, no)]);
        assert_eq!(keys(&numbered), [b"1", b"2"]);
        let unnumbered = told("claude-trust-unnumbered.txt", 120);
        assert_eq!(texts(&unnumbered), [(1, no), (2, yes)]);
        assert_eq!(keys(&unnumbered), [&b"\r"[..], b"\x1b[B\r"]);
        // The first is drawn over two rows.
        let update = told("codex-update.txt", 100);
        assert!(
            update.told[0].text.ends_with("eval \"$s\"'`)"),
            "{update:?}"
        );
        let rest = [(2, "Skip"), (3, "Skip until next version")];
        assert_eq!(texts(&update)[1..], rest);
        assert_eq!(choices(["$ ls", "a  b"], 100), None);
    }

    /// The second option goes on in a row that stands where an option would:
    /// it is no third option, and the one below it is no fourth.
    #[test]
    fn a_wrapped_option_without_a_number_is_one_option() {
        let menu = told("unnumbered-wrapped.txt", 56);
        let options = [
            (1, "No, exit"),
            (2, "Yes, and trust every folder below this one from now on"),
            (3, "Yes, I trust this folder"),
        ];
        assert_eq!(texts(&menu), options);
        assert_eq!(keys(&menu), [&b"\r"[..], b"\x1b[B\r", b"\x1b[B\x1b[B\r"]);
        // Where the word had room, or begins as an option does, nobody can
        // tell, so no number is given.
        assert_eq!(told("unnumbered-wrapped.txt", 100), Choices::unsure());
        let unclear = [
            "Trust?",
            " ❯ No, exit",
            "   Yes, and trust every folder below",
            "   Documents",
            " Enter to confirm · Esc to cancel",
        ];
        assert_eq!(choices(unclear, 40), Some(Choices::unsure()));
    }

    #[test]
    fn options_out_of_sight_are_said_to_be_missing() {
        let menu = told("numbered-scrolled.txt", 60);
        assert_eq!(texts(&menu), [(3, "Sonnet"), (4, "Haiku"), (5, "Other")]);
        assert!(menu.left_out.unwrap().contains("out of sight"));
        // Without numbers, no place from the top can be told.
        let footer = " Enter to confirm · Esc to cancel";
        let rows = ["   Sonnet", " ❯ Haiku", "", footer];
        assert_eq!(choices(rows, 60), Some(Choices::unsure()));
        let rows = [" ↑ 2 more", "   Sonnet", " ❯ Haiku", "", footer];
        assert_eq!(choices(rows, 60), Some(Choices::unsure()));
    }

    #[test]
    fn a_number_inside_an_options_text_is_no_option() {
        let menu = told("numbered-nested.txt", 60);
        let first = "Run both steps: 1. build the app 2. delete the old one";
        assert_eq!(texts(&menu), [(1, first), (2, "Only build"), (3, "No")]);
        assert_eq!(menu.left_out, None);
    }

    /// The menu takes `1` of a `10` as its first option.
    #[test]
    fn an_option_from_ten_on_is_not_offered_by_number() {
        let menu = told("numbered-ten.txt", 60);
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
        let menu = choices(rows, 60).unwrap();
        assert_eq!(texts(&menu), [(1, "Yes"), (2, "No")]);
    }
}
