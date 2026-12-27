//! The options of the menu a screen asks with, each with the keys that choose
//! it. What a caller is told and what is pressed for it both come from
//! [`choices`], so a number never chooses another option than the one told.

use super::{
    MARK_WITHIN, QUESTION_WITHIN, clip, codex_form, form_footer, is_above_composer,
    is_below_numbered, marked_option, option_text, unframe, unnumbered_menu, with_text,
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

/// What answers the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// One of its options.
    Choice,
    /// Words to the agent, typed into its empty answer and submitted.
    Words,
    /// The value of a field in a connector's form, typed and submitted as
    /// it is: the connector gets it, not the agent.
    Value,
    /// Nothing from here: someone is writing in it, and what is typed or
    /// submitted would go with what they wrote.
    Draft,
}

/// What a menu offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    pub takes: Takes,
    /// Its options that a number chooses for sure; none when the screen does
    /// not say where one option ends and the next begins.
    pub told: Vec<Choice>,
    /// Why there are options that `told` leaves out, if there may be any.
    pub left_out: Option<&'static str>,
}

impl Choices {
    fn unsure() -> Choices {
        Choices {
            takes: Takes::Choice,
            told: Vec::new(),
            left_out: Some("The screen does not show for sure where each option begins."),
        }
    }

    /// A form that offers no option.
    fn none(takes: Takes) -> Choices {
        Choices {
            takes,
            told: Vec::new(),
            left_out: None,
        }
    }
}

/// The options of the menu at the bottom of `rows`, or what else answers it;
/// `None` when it shows no menu.
pub fn choices<'a>(rows: impl IntoIterator<Item = &'a str>) -> Option<Choices> {
    let rows: Vec<&str> = rows.into_iter().map(str::trim_end).collect();
    if let Some(form) = codex(&rows) {
        return Some(form);
    }
    match unnumbered_menu(&rows).filter(|menu| is_below_numbered(&rows, menu)) {
        Some(menu) => {
            let options = &rows[menu.first..menu.first + menu.count];
            let above = menu.first.checked_sub(1).map(|i| rows[i]);
            Some(unnumbered(options, menu.marked, above).unwrap_or_else(Choices::unsure))
        }
        None if is_above_composer(&rows) => None,
        None => numbered(&rows),
    }
}

/// What answers Codex's question or form at the bottom of `rows`; `None`
/// when it shows none. Codex 0.179.0 takes a digit as the choice only while
/// the options have the keys: with the notes open, or in an answer of words,
/// it is written there. An answer that starts `1. ` looks like an option, so
/// the footer decides, and where it does not say, no number is given.
fn codex(rows: &[&str]) -> Option<Choices> {
    let (text, heads) = with_text(rows.iter().copied());
    let last = heads.iter().rposition(|head| *head).unwrap_or(0);
    let footer = text.get(last..)?.join(" ");
    // Asked before answers are submitted with some left out.
    if footer.contains("enter to confirm or esc to go back") {
        let near = &text[text.len().saturating_sub(MARK_WITHIN + QUESTION_WITHIN)..];
        let unanswered = near.join(" ").contains("unanswered question");
        return Some(Choices {
            left_out: Some(match unanswered {
                true => "A number only moves the mark here.",
                false => "The screen does not show for sure what a number does here.",
            }),
            ..Choices::none(Takes::Choice)
        });
    }
    form_footer(&text)?;
    if footer.contains(" to clear notes") {
        return Some(Choices::none(Takes::Draft));
    }
    let Some(form) = codex_form(&text) else {
        // Its heading is out of sight.
        return Some(Choices::unsure());
    };
    let field = text[form.heading].starts_with("Field ");
    let body = &text[form.heading + 1..form.footer];
    let mut marks = body.iter().filter(|row| row.starts_with('›'));
    let marked = match (marks.next(), marks.next()) {
        (Some(marked), None) => marked,
        (None, _) => return Some(Choices::unsure()),
        _ => return Some(Choices::none(Takes::Draft)),
    };
    let empty = ["› Type your answer", "› Type your answer (optional)"];
    if empty.contains(marked) {
        return Some(Choices::none(match field {
            true => Takes::Value,
            false => Takes::Words,
        }));
    }
    if !marked_option(marked) {
        return Some(Choices::none(Takes::Draft));
    }
    // A form of one field that can be declined has the same footer over
    // options and words; a request to allow something cannot be declined.
    let options = match field {
        true => {
            footer.contains(" to navigate fields")
                || (footer.contains(" to cancel") && !footer.contains(" to decline"))
        }
        false => footer.contains(" to add notes"),
    };
    Some(match (options, field) {
        (true, _) => numbered(rows).unwrap_or_else(Choices::unsure),
        (false, true) => Choices::unsure(),
        (false, false) => Choices::none(Takes::Draft),
    })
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
        takes: Takes::Choice,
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
            .take_while(|row| !row.is_empty())
            .take_while(|row| !is_ticked || indent(row) > label);
        let text = more.fold(begun.text, |text, row| format!("{text} {}", words(row)));
        Some(Choice {
            number: begun.number,
            text: clip(text),
            keys: begun.number.to_string().into_bytes(),
        })
    });
    Some(Choices {
        takes: Takes::Choice,
        // The menu takes the first digit it gets.
        told: told.filter(|choice| choice.number < 10).collect(),
        left_out: match (top > 1, last > 9) {
            (true, _) if is_ticked => Some(
                "The options before these are out of sight. A number only ticks its option or \
                 takes the tick away; the row that goes on, below them, has no number.",
            ),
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
    use super::super::waiting;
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

    #[test]
    fn codexs_questions_tell_their_options() {
        let three = [
            (1, "Option 1 First choice."),
            (2, "Option 2 Second choice."),
        ];
        for name in [
            "codex-question.txt",
            "codex-question-countdown.txt",
            "codex-question-footer.txt",
        ] {
            let menu = told(name);
            assert_eq!(texts(&menu)[..2], three, "{name}");
            assert_eq!(keys(&menu)[..3], [b"1", b"2", b"3"], "{name}");
            assert_eq!((menu.takes, menu.left_out), (Takes::Choice, None), "{name}");
        }
        assert_eq!(told("codex-question.txt").told.len(), 4);
        let allow = told("codex-form-allow.txt");
        assert_eq!(allow.told.len(), 4);
        assert!(allow.told[0].text.starts_with("Allow "), "{allow:?}");
        assert_eq!(keys(&allow), [b"1", b"2", b"3", b"4"]);
        let long = told("codex-question-long.txt");
        let numbers: Vec<usize> = long.told.iter().map(|choice| choice.number).collect();
        assert_eq!(numbers, [1, 2]);
        let hidden = told("codex-question-hidden.txt");
        assert_eq!(hidden.told[0].number, 2);
        assert!(hidden.left_out.unwrap().contains("out of sight"));
    }

    /// A draft that is a numbered list is drawn as options are; only the
    /// footer can tell them apart, and for one field it does not.
    #[test]
    fn a_forms_options_are_numbered_only_where_its_footer_tells_them_from_words() {
        assert_eq!(told("codex-form-options.txt"), Choices::unsure());
        let form = |footer: &'static str| {
            let heading = "  Field 1/2 (2 required unanswered)";
            let options = ["  Pick", "  › 1. Build", "    2. Delete", ""];
            choices([&[heading][..], &options, &[footer]].concat()).unwrap()
        };
        let several =
            "  enter to submit answer | ←/→ to navigate fields | f6 to decline | esc to cancel";
        assert_eq!(texts(&form(several)), [(1, "Build"), (2, "Delete")]);
        let words =
            "  enter to submit answer | ⌃p / ⌃n change field | f6 to decline | esc to cancel";
        assert_eq!(form(words), Choices::unsure());
        // Its end is cut off.
        assert_eq!(form("  enter to submit answer …"), Choices::unsure());
    }

    #[test]
    fn a_question_is_known_by_its_heading_with_a_page_or_a_countdown() {
        let footer = "  pgup/pgdn to page | tab to add notes | enter to submit answer";
        for heading in [
            "  page 2/10 · Q1/1",
            "  page 2/10 · auto-resolves in 0m 59s",
            "  Question 1/1 · page 2/3 (pgup/pgdn)",
            "  Question 1/1 · auto-resolves in 0m 59s",
            "  Question 1/1 (1 unanswered) · page 2/3",
        ] {
            let rows = [
                heading,
                "  the rest?",
                "  › 1. Build",
                "    2. Not",
                "",
                footer,
            ];
            assert_eq!(texts(&choices(rows).unwrap()), [(1, "Build"), (2, "Not")]);
            assert_eq!(waiting(rows).as_deref(), Some("the rest?"));
        }
        let rows = [
            "  page 2/10 of it",
            "  › 1. Build",
            "    2. Not",
            "",
            footer,
        ];
        assert_eq!(choices(rows), Some(Choices::unsure()));
    }

    #[test]
    fn an_empty_answer_of_words_takes_words() {
        for name in ["codex-question-words.txt", "codex-question-wrapped.txt"] {
            assert_eq!(told(name), Choices::none(Takes::Words), "{name}");
        }
        assert_eq!(told("codex-form-words.txt"), Choices::none(Takes::Value));
    }

    /// A digit would be written into it, and Enter would submit it.
    #[test]
    fn what_someone_is_writing_is_left_to_them() {
        let draft = Choices::none(Takes::Draft);
        assert_eq!(told("codex-question-notes.txt"), draft);
        assert_eq!(told("codex-form.txt"), draft);
        let question = |answer: &[&'static str], footer: &'static str| {
            let mut rows = vec!["  Question 1/1 (1 unanswered)", "  Share details.", ""];
            rows.extend(answer);
            rows.extend(["", footer]);
            choices(rows)
        };
        let words = "  enter to submit answer | esc to interrupt";
        let list = ["  › 1. Build it", "    2. Delete it"];
        assert_eq!(question(&list, words), Some(draft.clone()));
        assert_eq!(question(&["  › Build it"], words), Some(draft.clone()));
        // Notes that start with a number, under the marked option.
        let notes = ["  › 1. Build", "    2. Delete", "", "  › 2. as said"];
        let footer = "  tab or esc to clear notes | enter to submit answer";
        assert_eq!(question(&notes, footer), Some(draft.clone()));
        // Its heading is out of sight.
        assert_eq!(choices(notes.into_iter().chain(["", footer])), Some(draft));
    }

    #[test]
    fn a_codex_question_in_doubt_gives_no_number() {
        let menu = told("codex-question-unanswered.txt");
        assert!(menu.told.is_empty());
        assert!(menu.left_out.unwrap().contains("only moves the mark"));
        let footer = "  Press enter to confirm or esc to go back";
        let other = choices(["  Select a model", "  › 1. One", "    2. Two", "", footer]);
        let other = other.unwrap();
        assert!(other.told.is_empty());
        assert!(other.left_out.unwrap().contains("what a number does"));
        let footer = "  tab to add notes | enter to submit answer | esc to interrupt";
        // The heading is out of sight.
        let rows = ["  › 1. Build", "    2. Delete", "", footer];
        assert_eq!(choices(rows), Some(Choices::unsure()));
        // Nothing is marked.
        let heading = "  Question 1/1 (1 unanswered)";
        let footer = "  enter to submit answer | esc to interrupt";
        let rows = [
            heading,
            "  Which?",
            "",
            "    1. Build",
            "    2. Delete",
            "",
            footer,
        ];
        assert_eq!(choices(rows), Some(Choices::unsure()));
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
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/waiting/claude-ask-several.txt"
        );
        let text = std::fs::read_to_string(path).unwrap();
        // The top scrolled away, with the mark on the second.
        let below = text.split_once("2. [ ] Swan").unwrap().1;
        let rows = format!("  ❯ 2. [ ] Swan{below}");
        let left_out = choices(rows.lines()).unwrap().left_out.unwrap();
        assert!(left_out.contains("out of sight") && left_out.contains("has no number"));
        // With the mark on that row, the option above it is not number 1.
        assert_eq!(told("claude-ask-several-next.txt"), Choices::unsure());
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
