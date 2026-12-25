//! Whether a pane's screen shows a program asking the user something
//! (issue #18). Read from the screen the server already holds, after output,
//! never on a timer.
//!
//! Claude Code and Codex ask the same way: a numbered menu with one option
//! marked (`❯` in Claude Code, `›` in Codex), near the bottom of the screen,
//! with a footer that says Esc cancels (or names Enter and Esc, as Codex's
//! "enter continue · esc skip" does), or options that answer yes or no. A
//! screen counts as waiting only when it has both, so other programs stay
//! active or idle, never wrongly waiting. Antigravity, and Claude Code's
//! folder-trust question since 2.1.337, mark one of two or more options
//! that carry no numbers (`>`, `❯`), right over a footer that says how to
//! choose (`↑/↓ Navigate · enter Confirm`, `Enter to confirm · Esc to
//! cancel`); their composers carry the same marks, so there the menu's
//! shape and its footer decide. Codex's questions and forms carry a heading
//! of their own (`Question 1/2 (2 unanswered)`), and some take words rather
//! than an option, so there the heading and the footer decide.

pub mod harness;

/// The rows at the bottom of the screen that may hold the marked option.
/// Below it come the other options, the footer, and maybe a status line.
const MARK_WITHIN: usize = 10;

/// How far above the options the question may be.
const QUESTION_WITHIN: usize = 8;

/// The longest question kept, in characters.
const MAX_QUESTION: usize = 200;

/// The question a waiting screen asks, or `None` if it isn't waiting. A
/// menu that asks no question (Codex's update menu) is asked by its heading:
/// the first row of the block just above its options, set apart by blank
/// rows above and below it. The question is empty if neither is on screen,
/// as when a narrow pane cuts it.
pub fn waiting<'a>(rows: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let drawn: Vec<&str> = rows.into_iter().map(str::trim_end).collect();
    let (rows, heads) = with_text(drawn.iter().copied());
    if let Some(form) = codex_form(&rows, &heads) {
        return Some(form.asks);
    }
    let bottom = rows.len().saturating_sub(MARK_WITHIN);
    let numbered = (bottom..rows.len()).rev().find(|&i| marked_option(rows[i]));
    let menu = unnumbered_menu(&drawn)
        .filter(|menu| numbered.is_none() || is_below_numbered(&drawn, menu));
    let Some(marked) = numbered.filter(|_| menu.is_none()) else {
        let menu = menu?;
        let above: Vec<&str> = (drawn[..menu.first].iter().copied())
            .map(unframe)
            .filter(|row| !row.is_empty())
            .collect();
        return Some(question(
            &above[above.len().saturating_sub(QUESTION_WITHIN)..],
        ));
    };
    let near = &rows[marked.saturating_sub(QUESTION_WITHIN)..];
    let answers = near
        .iter()
        .filter_map(|row| option_text(row))
        .any(|text| text.starts_with("Yes") || text.starts_with("No"));
    let footer = rows[marked..].iter().any(|row| {
        let row = row.to_lowercase();
        row.contains("esc to cancel")
            || row.contains("enter to confirm")
            || (row.contains("enter") && row.contains("esc"))
    });
    if !answers && !footer {
        return None;
    }
    // The options run up from the marked one; the question is above them.
    let mut first = marked;
    while first > 0 && option_text(rows[first - 1]).is_some() {
        first -= 1;
    }
    let above = first.saturating_sub(QUESTION_WITHIN);
    let asked = question(&rows[above..first]);
    if !asked.is_empty() || !heads[first] {
        return Some(asked);
    }
    let heading = (above..first).rev().find(|&i| heads[i]);
    Some(heading.map_or(asked, |i| clip(rows[i].to_owned())))
}

/// One of Codex's questions (`Question 1/2 (2 unanswered)`) or a connector's
/// form it shows (`Field 1/5 (2 required unanswered)`).
struct Form {
    /// What it asks: the first paragraph under its heading.
    asks: String,
    /// It has options to choose from; without them it takes words.
    options: bool,
}

/// How many rows of text at the bottom of the screen may hold a form's
/// footer, which a narrow pane wraps.
const FORM_FOOTER: usize = 4;

/// The form at the bottom of `rows` (those with text, unframed, `heads`
/// saying which had a blank row above), or `None`: its heading, and under it
/// a footer that says how to submit, with no composer below.
fn codex_form(rows: &[&str], heads: &[bool]) -> Option<Form> {
    let heading = rows.iter().rposition(|row| form_heading(row))?;
    let footer = rows.iter().rposition(|row| row.contains(" to submit"))?;
    if footer <= heading
        || footer + FORM_FOOTER < rows.len()
        || rows[footer..].iter().any(|row| row.starts_with(['›', '❯']))
    {
        return None;
    }
    let options = rows[heading + 1..footer]
        .iter()
        .any(|row| marked_option(row));
    // A connector's form names its server before it asks.
    let first = heading + 1 + usize::from(rows[heading + 1].starts_with("Server: "));
    let mut asks = String::new();
    for at in first..footer {
        let answer = rows[at].starts_with('›') || option_text(rows[at]).is_some();
        if answer || (at > first && heads[at]) {
            break;
        }
        if !asks.is_empty() {
            asks.push(' ');
        }
        asks.push_str(rows[at]);
    }
    Some(Form {
        asks: clip(asks),
        options,
    })
}

/// `Question 1/2 (2 unanswered)`, `Field 1/1`.
fn form_heading(row: &str) -> bool {
    let Some(rest) = (row.strip_prefix("Question ")).or_else(|| row.strip_prefix("Field ")) else {
        return false;
    };
    let (count, more) = rest.split_once(' ').unwrap_or((rest, "("));
    let number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    more.starts_with('(')
        && (count.split_once('/')).is_some_and(|(at, of)| number(at) && number(of))
}

/// Whether the screen asks for words, not for one of its options: what is
/// typed there and submitted is the answer.
pub fn takes_words<'a>(rows: impl IntoIterator<Item = &'a str>) -> bool {
    let (rows, heads) = with_text(rows.into_iter().map(str::trim_end));
    codex_form(&rows, &heads).is_some_and(|form| !form.options)
}

/// The rows with text, unframed, and for each whether a blank row came
/// before it.
fn with_text<'a>(drawn: impl Iterator<Item = &'a str>) -> (Vec<&'a str>, Vec<bool>) {
    let mut blank = false;
    let (mut rows, mut heads) = (vec![], vec![]);
    for row in drawn.map(unframe) {
        if !row.is_empty() {
            rows.push(row);
            heads.push(blank);
        }
        blank = row.is_empty();
    }
    (rows, heads)
}

/// A menu whose options carry no numbers, in rows as drawn.
struct Menu {
    /// The row of its first option.
    first: usize,
    /// How many options it has.
    count: usize,
    /// Which of them is marked, from 0.
    marked: usize,
}

/// The menu whose options carry no numbers at the bottom of `rows` (as
/// drawn, each trimmed at its end), or `None`: two or more options at one
/// indent, one of them marked, with only blank rows between the last and a
/// footer that says how to choose.
fn unnumbered_menu(rows: &[&str]) -> Option<Menu> {
    let text: Vec<usize> = (0..rows.len())
        .filter(|&i| !rows[i].trim().is_empty())
        .collect();
    let bottom = text.len().saturating_sub(MARK_WITHIN);
    let (footer, marks) = (bottom..text.len())
        .rev()
        .find_map(|k| unnumbered_footer(rows[text[k]]).map(|marks| (k, marks)))?;
    let last = text[footer.checked_sub(1)?];
    let (marked, column) = (text[..footer].iter().rev().take(MARK_WITHIN))
        .find_map(|&i| unnumbered_option(rows[i], marks).map(|column| (i, column)))?;
    // The other options' text stands where the marked one's does.
    let indent = column + 2;
    let option = |row: &str| {
        let row = row.as_bytes();
        row.len() > indent && row[..indent].iter().all(|&b| b == b' ') && row[indent] != b' '
    };
    if !rows[marked + 1..=last].iter().all(|row| option(row)) {
        return None;
    }
    let first = marked
        - (rows[..marked].iter().rev())
            .take_while(|row| option(row))
            .count();
    let count = last + 1 - first;
    (count > 1).then_some(Menu {
        first,
        count,
        marked: marked - first,
    })
}

/// Whether `menu` is drawn below any marked numbered row, so that it has the
/// keys: that row is then a composer holding a message that starts `1. `, or
/// an answered menu.
fn is_below_numbered(rows: &[&str], menu: &Menu) -> bool {
    !rows[menu.first..]
        .iter()
        .any(|row| marked_option(unframe(row)))
}

/// The marks a chosen option may carry over this footer of a menu whose
/// options carry no numbers, or `None` if the row is no such footer.
/// Antigravity marks it `>` over `↑/↓ Navigate · enter Confirm`; Claude
/// Code 2.1.337 marks its folder-trust question's `❯` over `Enter to
/// confirm · Esc to cancel` (ahjo-iclt), and Freehand its menus' `❯` over
/// `↑↓ move · enter select · esc cancel`. A row that starts with a mark is
/// a composer's, never a footer.
fn unnumbered_footer(row: &str) -> Option<&'static [char]> {
    let row = row.trim_start();
    if row.starts_with(['>', '❯', '›']) {
        return None;
    }
    let row = row.to_lowercase();
    if row.contains("navigate") && row.contains("enter confirm") {
        Some(&['>'])
    } else if row.contains("enter to confirm") && row.contains("esc to cancel")
        || row.contains("enter select") && row.contains("esc cancel")
    {
        Some(&['❯', '›'])
    } else {
        None
    }
}

/// Where the mark stands in a row that holds an option marked with one of
/// `marks` and not numbered (`> Yes, I trust this folder`, ` ❯ No, exit`);
/// `None` if the row holds none.
fn unnumbered_option(row: &str, marks: &[char]) -> Option<usize> {
    let text = row.trim_start();
    let rest = text.strip_prefix(marks)?.strip_prefix(' ')?;
    (!rest.trim().is_empty() && option_text(rest).is_none()).then(|| row.len() - text.len())
}

/// The keys that choose option `n` (from 1) of a menu whose options are
/// not numbered (Antigravity's, Claude Code's folder-trust question):
/// arrows from the marked option to it, then Enter. `None` when the screen
/// shows no such menu, or it has no option `n`; a numbered menu's key is
/// its number.
pub fn menu_keys<'a>(rows: impl IntoIterator<Item = &'a str>, n: usize) -> Option<Vec<u8>> {
    let rows: Vec<&str> = rows.into_iter().map(str::trim_end).collect();
    let menu = unnumbered_menu(&rows)?;
    let to = n.checked_sub(1).filter(|&to| to < menu.count)?;
    let arrow: &[u8] = if to > menu.marked {
        b"\x1b[B"
    } else {
        b"\x1b[A"
    };
    let mut keys = arrow.repeat(to.abs_diff(menu.marked));
    keys.push(b'\r');
    Some(keys)
}

/// A row without a box's side borders, trimmed.
fn unframe(row: &str) -> &str {
    row.trim()
        .trim_start_matches(['│', '┃', '║'])
        .trim_end_matches(['│', '┃', '║'])
        .trim()
}

/// `❯ 1. Yes` or `› 2. No`: an option with the selection mark on it.
fn marked_option(row: &str) -> bool {
    row.strip_prefix(['❯', '›'])
        .is_some_and(|rest| option_text(rest.trim_start()).is_some())
}

/// The text of the numbered option marked at the bottom of `rows`, which a
/// composer holding a message that starts `1. ` also looks like. `None` when
/// a menu without numbers is below it, which is what Enter would answer.
pub(crate) fn marked<'a>(rows: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let rows: Vec<&str> = rows.into_iter().map(str::trim_end).collect();
    if unnumbered_menu(&rows).is_some_and(|menu| is_below_numbered(&rows, &menu)) {
        return None;
    }
    rows.into_iter()
        .map(unframe)
        .rev()
        .filter(|row| !row.is_empty())
        .take(MARK_WITHIN)
        .find(|row| marked_option(row))
        .and_then(option_text)
}

/// Whether `message` starts with the numbered line `option` is drawn from.
pub(crate) fn starts_with_option(message: &str, option: &str) -> bool {
    let first = message.trim_start().lines().next().and_then(option_text);
    !option.is_empty() && first.is_some_and(|first| first.starts_with(option))
}

/// The text of a numbered option, marked or not: `2. No, exit` gives
/// `No, exit`.
fn option_text(row: &str) -> Option<&str> {
    let row = row.strip_prefix(['❯', '›']).unwrap_or(row).trim_start();
    let digits = row.len() - row.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || digits > 2 {
        return None;
    }
    row[digits..].strip_prefix(". ").map(str::trim_start)
}

/// The last sentence ending in `?` in these rows, joined across the rows a
/// narrow screen wrapped it over. Empty if there is none.
fn question(rows: &[&str]) -> String {
    let Some(end) = rows.iter().rposition(|row| row.contains('?')) else {
        return String::new();
    };
    let last = rows[end];
    let mut text = last[..=last.rfind('?').unwrap()].to_owned();
    // A wrapped question continues a row above that ends mid-sentence.
    let mut at = end;
    while at > 0 && !text.starts_with(char::is_uppercase) && !ends_sentence(rows[at - 1]) {
        at -= 1;
        text = format!("{} {text}", rows[at]);
    }
    // Only the sentence that asks.
    if let Some(start) = text[..text.len() - 1].rfind(['.', '!', '?', ':']) {
        let rest = text[start + 1..].trim_start();
        if rest.starts_with(char::is_uppercase) {
            text = rest.to_owned();
        }
    }
    clip(text)
}

/// At most [`MAX_QUESTION`] characters of `text`.
fn clip(text: String) -> String {
    match text.char_indices().nth(MAX_QUESTION) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    }
}

fn ends_sentence(row: &str) -> bool {
    row.ends_with(['.', '!', '?', ':'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &str) -> String {
        let path = format!(
            "{}/tests/fixtures/waiting/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    fn fixture(name: &str) -> Option<String> {
        waiting(text(name).lines())
    }

    #[test]
    fn claude_code_asks() {
        assert_eq!(
            fixture("claude-trust.txt").as_deref(),
            Some("Is this a project you created or one you trust?")
        );
        assert_eq!(
            fixture("claude-permission.txt").as_deref(),
            Some("Do you want to proceed?")
        );
    }

    /// Claude Code 2.1.337 asks to trust a folder with options that carry
    /// no numbers, `No, exit` chosen first: a brief pasted with Enter
    /// there quit it (ahjo-iclt).
    #[test]
    fn claude_codes_unnumbered_trust_question_asks() {
        let text = std::fs::read_to_string(format!(
            "{}/tests/fixtures/waiting/claude-trust-unnumbered.txt",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let asked = Some("Is this a project you created or one you trust?");
        assert_eq!(waiting(text.lines()).as_deref(), asked);
        assert_eq!(menu_keys(text.lines(), 1).as_deref(), Some(&b"\r"[..]));
        assert_eq!(
            menu_keys(text.lines(), 2).as_deref(),
            Some(&b"\x1b[B\r"[..])
        );
        assert_eq!(menu_keys(text.lines(), 3), None);
        // With the other option chosen.
        let moved = text
            .replace(" ❯ No, exit", "   No, exit")
            .replace("   Yes, I trust", " ❯ Yes, I trust");
        assert_eq!(waiting(moved.lines()).as_deref(), asked);
        assert_eq!(
            menu_keys(moved.lines(), 1).as_deref(),
            Some(&b"\x1b[A\r"[..])
        );
        assert_eq!(menu_keys(moved.lines(), 2).as_deref(), Some(&b"\r"[..]));
    }

    /// Claude Code's composer carries the mark its menus do: a draft in it
    /// asks nothing, idle or mid-turn.
    #[test]
    fn a_draft_in_claude_codes_composer_does_not_ask() {
        for name in ["claude-agents.txt", "claude-working.txt"] {
            let path = format!(
                "{}/tests/fixtures/waiting/{name}",
                env!("CARGO_MANIFEST_DIR")
            );
            let text = std::fs::read_to_string(&path).unwrap();
            let composer = |row: &&str| row.trim() == "❯";
            assert!(text.lines().any(|row| composer(&row)), "{name}");
            let drafted = text.lines().map(|row| match composer(&row) {
                true => "❯ Should we cancel? Enter to confirm",
                false => row,
            });
            assert_eq!(waiting(drafted), None, "{name}");
        }
    }

    /// A menu without numbers is two or more options right over its
    /// footer: a lone marked row, or rows that are not options between
    /// them, ask nothing, and are never answered with keys.
    #[test]
    fn a_menu_without_numbers_needs_its_options_over_its_footer() {
        let footer = " Enter to confirm · Esc to cancel";
        let menu = [" ❯ No, exit", "   Yes, I trust this folder", "", footer];
        assert!(waiting(menu).is_some());
        let not_menus: [&[&str]; 5] = [
            // A draft, or an echoed prompt, over a reply in those words.
            &["❯ draft the plan", "", footer],
            // A wrapped draft, its composer closed by a border.
            &["❯ draft the plan", "  and the rest", "──────", footer],
            // A row between the options and the footer.
            &[menu[0], menu[1], "Checking the folder", "", footer],
            // A row that is not an option among them.
            &[menu[0], "     (it may run code)", menu[1], "", footer],
            // Only half the footer's words.
            &[menu[0], menu[1], "", " Esc to cancel"],
        ];
        for rows in not_menus {
            assert_eq!(waiting(rows.iter().copied()), None, "{rows:?}");
            assert_eq!(menu_keys(rows.iter().copied(), 1), None, "{rows:?}");
        }
    }

    /// A composer still showing a message that starts `1. ` over a menu
    /// without numbers: the menu asks, and the composer's row is not its
    /// marked option (ahjo-nsb6).
    #[test]
    fn a_menu_without_numbers_below_a_numbered_message_is_what_asks() {
        let message = [
            "────────────────────",
            "❯ 1. Tidy the island",
            "────────────────────",
        ];
        let menu = [
            "Is this a project you trust?",
            "",
            " ❯ No, exit",
            "   Yes, I trust this folder",
            "",
            " Enter to confirm · Esc to cancel",
        ];
        let both = || message.into_iter().chain(menu);
        assert_eq!(marked(message), Some("Tidy the island"));
        assert_eq!(marked(both()), None);
        assert_eq!(
            waiting(both()).as_deref(),
            Some("Is this a project you trust?")
        );
        // A numbered menu below it still asks as itself.
        let numbered = ["Proceed?", "❯ 1. Yes", "  2. No", "Esc to cancel"];
        let both = || message.into_iter().chain(numbered);
        assert_eq!(marked(both()), Some("Yes"));
        assert_eq!(waiting(both()).as_deref(), Some("Proceed?"));
    }

    #[test]
    fn codex_asks() {
        assert_eq!(
            fixture("codex-exec.txt").as_deref(),
            Some("Would you like to run the following command?")
        );
        assert_eq!(
            fixture("codex-network.txt").as_deref(),
            Some("Do you want to approve network access to \"example.com\"?")
        );
        // Cut off by a narrow pane: still waiting, with no question.
        assert_eq!(fixture("codex-narrow.txt").as_deref(), Some(""));
        // Its update menu at start asks no question: its heading says what
        // it asks (ahjo-ufz), wrapped option or not.
        assert_eq!(
            fixture("codex-update.txt").as_deref(),
            Some("Update available · 0.167.0 → 0.167.2")
        );
        assert_eq!(
            fixture("codex-update-wide.txt").as_deref(),
            Some("Update available · 0.170.0 → 0.171.0")
        );
    }

    /// Codex 0.179.0's own snapshots of its questions and forms
    /// (github.com/openai/codex, `codex-rs/tui`), as it draws them.
    #[test]
    fn codexs_questions_and_forms_ask() {
        for (name, asks) in [
            ("codex-question.txt", "Choose an option."),
            ("codex-question-countdown.txt", "Choose an option."),
            ("codex-question-footer.txt", "Choose an option."),
            ("codex-question-notes.txt", "Choose an option."),
            ("codex-question-words.txt", "Share details."),
            ("codex-question-wrapped.txt", "Review the release"),
            ("codex-form.txt", "Complete your order"),
            (
                "codex-form-options.txt",
                "Review https://github.com/openai/ codex/pull/12345?diff=split before choosing.",
            ),
        ] {
            assert_eq!(fixture(name).as_deref(), Some(asks), "{name}");
        }
    }

    #[test]
    fn only_a_question_without_options_takes_words() {
        let takes = |name: &str| takes_words(text(name).lines());
        assert!(takes("codex-question-words.txt"));
        assert!(takes("codex-form.txt"));
        for name in [
            "codex-question.txt",
            "codex-question-notes.txt",
            "codex-form-options.txt",
            "codex-exec.txt",
            "codex-working.txt",
        ] {
            assert!(!takes(name), "{name}");
        }
    }

    #[test]
    fn a_codex_question_quoted_above_the_composer_does_not_ask() {
        let quoted = text("codex-question-words.txt");
        let composer = ["", "› Ask Codex to do anything", "", "  ? for shortcuts"];
        assert_eq!(waiting(quoted.lines().chain(composer)), None);
        let output = ["• It asked that.", "• Then it went on."];
        assert_eq!(waiting(quoted.lines().chain(output).chain(output)), None);
        // Its words alone, with no footer.
        let heading = ["Question 1/1 (1 unanswered)", "Share details."];
        assert_eq!(waiting(heading), None);
    }

    #[test]
    fn freehand_asks() {
        // Its trust question (Freehand 0.1.5), as `capture-pane -p` shows it.
        let rows = [
            " Do you trust the files in this folder?",
            " /work",
            " Either way, commands run with your permissions: Freehand has no sandbox.",
            "",
            " ❯ Yes, I trust this folder  its AGENTS.md and project skills are loaded",
            "   No                        its AGENTS.md and project skills are left out",
            "",
            " ↑↓ move · enter select · esc cancel",
        ];
        assert_eq!(
            waiting(rows).as_deref(),
            Some("Do you trust the files in this folder?")
        );
        assert_eq!(menu_keys(rows, 2), Some(b"\x1b[B\r".to_vec()));
    }

    #[test]
    fn antigravity_asks() {
        // Its trust dialog (Antigravity CLI 1.5.21), with either option
        // chosen.
        let mut rows = vec![
            "Accessing workspace:",
            "",
            "/tmp/work",
            "",
            "Do you trust the contents of this project?",
            "",
            "Antigravity CLI requires permission to read, edit, and execute files here.",
            "",
            "> Yes, I trust this folder",
            "  No, exit",
            "",
            "  ↑/↓ Navigate · enter Confirm",
        ];
        let asked = Some("Do you trust the contents of this project?");
        assert_eq!(waiting(rows.iter().copied()).as_deref(), asked);
        rows[8] = "  Yes, I trust this folder";
        rows[9] = "> No, exit";
        assert_eq!(waiting(rows.iter().copied()).as_deref(), asked);
        // Its options are chosen with the arrows and Enter.
        let screen = [
            "Do you trust the contents of this project?",
            "",
            "> Yes, I trust this folder",
            "  No, exit",
            "",
            "  ↑/↓ Navigate · enter Confirm",
        ];
        assert_eq!(menu_keys(screen, 1).as_deref(), Some(&b"\r"[..]));
        assert_eq!(menu_keys(screen, 2).as_deref(), Some(&b"\x1b[B\r"[..]));
        assert_eq!(menu_keys(screen, 3), None);
        assert_eq!(menu_keys(screen, 0), None);
        let moved = [
            screen[0],
            "",
            "  Yes, I trust this folder",
            "> No, exit",
            "",
            screen[5],
        ];
        assert_eq!(menu_keys(moved, 1).as_deref(), Some(&b"\x1b[A\r"[..]));
        // A numbered menu is answered by its number.
        assert_eq!(
            menu_keys(["Proceed?", "❯ 1. Yes", "  2. No", "Esc to cancel"], 1),
            None
        );
        // Its composer, with a draft that asks something, does not ask.
        let composer = [
            "> Yes, the earlier draft",
            "─────────",
            "> Shall we? Navigate the tree and press enter confirm",
            "─────────",
            "? for shortcuts",
        ];
        assert_eq!(waiting(composer), None);
    }

    #[test]
    fn other_programs_never_wait() {
        for name in ["top.txt", "vim.txt", "shell.txt", "man-page.txt"] {
            assert_eq!(fixture(name), None, "{name}");
        }
    }

    #[test]
    fn a_menu_needs_answers_or_a_footer() {
        // A numbered list someone printed is not a question.
        assert_eq!(waiting(["Steps:", "› 1. Build", "  2. Test"]), None);
        // A marked menu with an Esc footer is, whatever its options say.
        assert_eq!(
            waiting(["Which model?", "❯ 1. Opus", "  2. Sonnet", "Esc to cancel"]).as_deref(),
            Some("Which model?")
        );
    }

    #[test]
    fn a_question_wrapped_over_rows_is_joined() {
        let rows = [
            "Would you like to run the following",
            "command?",
            "",
            "› 1. Yes, proceed (y)",
            "  2. No, and tell Codex what to do differently (esc)",
        ];
        assert_eq!(
            waiting(rows).as_deref(),
            Some("Would you like to run the following command?")
        );
    }

    #[test]
    fn a_boxed_prompt_is_read_inside_its_borders() {
        let rows = [
            "╭──────────────────────────╮",
            "│ Do you want to proceed?  │",
            "│ ❯ 1. Yes                 │",
            "│   2. No                  │",
            "╰──────────────────────────╯",
        ];
        assert_eq!(waiting(rows).as_deref(), Some("Do you want to proceed?"));
    }

    #[test]
    fn a_menu_that_scrolled_up_is_not_waiting() {
        let mut rows = vec!["Do you want to proceed?", "❯ 1. Yes", "  2. No"];
        rows.extend(["output"; MARK_WITHIN]);
        assert_eq!(waiting(rows), None);
    }
}
