//! What each key does, cell by cell, on made-up texts. A `|` is the caret,
//! a `¦` where the text has bars of its own; `‹` and `›` are the ends of a
//! selection.

use super::super::undo::TextEdit;
use super::edit::{Edit, On, Reach};
use super::map::{Block, Kind, Reading, Span, Style, read};
use std::ops::Range;

/// A text being typed in, as the view keeps it.
struct Sheet {
    text: String,
    at: Range<usize>,
    next: Option<Vec<Style>>,
    blocks: Vec<Block>,
    /// Each text before an edit.
    steps: Vec<String>,
}

enum Key {
    Type(&'static str),
    Paste(&'static str),
    Enter,
    Break,
    Back,
    Delete,
    BackWord,
    DeleteWord,
    Tab,
    Out,
    Bold,
    Em,
    Head(u8),
}
use Key::*;

/// The lines the reader is told to hide.
fn hidden(text: &str) -> Vec<Range<usize>> {
    let mut at = 0;
    let lines = text.split_inclusive('\n').map(|line| {
        at += line.len();
        (line, at - line.len()..at)
    });
    lines
        .filter(|(line, _)| line.starts_with("<!-- hide -->"))
        .map(|(_, bytes)| bytes)
        .collect()
}

fn see(text: &str, caret: usize) -> Vec<Block> {
    let name = |target: &str| (target == "trees/oak").then(|| "The Oak".to_string());
    let how = Reading {
        names: Some(&name),
        caret: Some(caret),
        hidden: hidden(text),
        ..Reading::default()
    };
    read(text, &how)
}

impl Sheet {
    fn new(marked: &str) -> Sheet {
        let mut text = marked.to_string();
        let mut take = |mark: char| {
            let at = text.find(mark)?;
            text.replace_range(at..at + mark.len_utf8(), "");
            Some(at)
        };
        let at = if let Some(at) = take('¦') {
            at..at
        } else if let Some(at) = take('‹') {
            at..take('›').expect("an end")
        } else {
            let at = take('|').expect("a caret");
            at..at
        };
        let blocks = see(&text, at.end);
        Sheet {
            text,
            at,
            next: None,
            blocks,
            steps: vec![],
        }
    }

    fn put(&mut self, edit: Edit) {
        self.steps.push(self.text.clone());
        self.text = edit.apply(&self.text);
        self.at = edit.selected;
        self.next = edit.next;
        self.blocks = edit.blocks;
        assert_eq!(self.blocks, see(&self.text, self.at.end), "blocks read");
    }

    /// Whether the key did anything.
    fn press(&mut self, key: &Key) -> bool {
        let blocks = std::mem::take(&mut self.blocks);
        let text = self.text.clone();
        let on = On {
            text: &text,
            blocks: &blocks,
            read: &see,
        };
        let (at, next) = (&self.at.clone(), self.next.clone());
        let next = next.as_deref();
        let edit = match key {
            Type(typed) => {
                let steps = on.typed(at, typed, next, on.typing(at, typed));
                self.blocks = blocks.clone();
                let any = !steps.is_empty();
                steps.into_iter().for_each(|edit| self.put(edit));
                return any;
            }
            Paste(markdown) => on.pasted(at, markdown),
            Enter => on.entered(at, next),
            Break => on.broken(at, next),
            Back => on.erased(at, true, Reach::Letter),
            Delete => on.erased(at, false, Reach::Letter),
            BackWord => on.erased(at, true, Reach::Word),
            DeleteWord => on.erased(at, false, Reach::Word),
            Tab => on.indented(at, false),
            Out => on.indented(at, true),
            Bold | Em => {
                let style = if matches!(key, Bold) {
                    Style::Bold
                } else {
                    Style::Em
                };
                if at.is_empty() {
                    self.next = on.toggled(at.start, next, &style);
                    self.blocks = blocks;
                    return true;
                }
                on.styled(at, &style)
            }
            Head(level) => on.headed(at, *level),
        };
        self.blocks = blocks.clone();
        let any = edit.is_some();
        if let Some(edit) = edit {
            self.put(edit);
        }
        any
    }

    fn shown(&self) -> String {
        let mut text = self.text.clone();
        if self.at.is_empty() {
            let mark = if text.contains('|') { '¦' } else { '|' };
            text.insert(self.at.start, mark);
        } else {
            text.insert(self.at.end, '›');
            text.insert(self.at.start, '‹');
        }
        text
    }

    fn drawn(&self) -> Vec<String> {
        let words = |b: &Block| b.pieces.iter().map(|p| p.text.clone()).collect::<Vec<_>>();
        self.blocks.iter().flat_map(words).collect()
    }
}

/// The text after the keys, each letter of a typed text a key of its own.
fn after(marked: &str, keys: &[Key]) -> String {
    pressed(marked, keys).shown()
}

fn pressed(marked: &str, keys: &[Key]) -> Sheet {
    let mut sheet = Sheet::new(marked);
    for key in keys {
        if let Type(words) = key {
            for (n, c) in words.char_indices() {
                sheet.press(&Type(&words[n..n + c.len_utf8()]));
            }
        } else {
            sheet.press(key);
        }
    }
    sheet
}

#[track_caller]
fn check(marked: &str, keys: &[Key], want: &str) {
    assert_eq!(after(marked, keys), want, "from {marked:?}");
}

#[track_caller]
fn nothing(marked: &str, key: Key) {
    let mut sheet = Sheet::new(marked);
    assert!(!sheet.press(&key), "{marked:?} became {:?}", sheet.shown());
}

// ---- Where typed text goes ----

#[test]
fn letters_go_after_the_letter_before() {
    check("|", &[Type("Hei")], "Hei|");
    check("O|e", &[Type("n")], "On|e");
    check("|One", &[Type("ä")], "ä|One");
    check("One|\n", &[Type(".")], "One.|\n");
    check("# T|\n\nx", &[Type("wo")], "# Two|\n\nx");
    check("- |", &[Type("a")], "- a|");
    check("-|", &[Type("a")], "- a|");
    check("> a|", &[Type("b")], "> ab|");
    check("One |two", &[Type("x")], "One x|two");
    check("a  \nb|", &[Type("c")], "a  \nbc|");
    check("a\n|b", &[Type("c")], "a\nc|b");
    check("a\\*|b", &[Type("c")], "a\\*c|b");
}

#[test]
fn a_style_goes_on_at_its_end_and_a_link_does_not() {
    check("**bo|** x", &[Type("l")], "**bol|** x");
    check("**|bo** x", &[Type("l")], "**l|bo** x");
    check("a *b|*", &[Type("c")], "a *bc|*");
    check("~~a|~~", &[Type("c")], "~~ac|~~");
    check("a **|b**", &[Type("c")], "a c|**b**");
    check("[ab|](x) c", &[Type("d")], "[ab](x)d| c");
    check("[a|b](x)", &[Type("d")], "[ad|b](x)");
    check("[|ab](x)", &[Type("d")], "d|[ab](x)");
    check("`ab|` c", &[Type("d")], "`ab`d| c");
    check("`a|b`", &[Type("d")], "`ad|b`");
    check("**[ab|](x)**", &[Type("d")], "**[ab](x)d|**");
    check("[[a/b|]]", &[Type("d")], "[[a/b]]d|");
    // A page's link whose words change still leads to its page.
    check("[[a/o|k]]", &[Type("a")], "[[a/ok|oa¦k]]");
}

#[test]
fn a_space_at_a_styles_edge_stands_outside_until_a_word_follows() {
    check("**bold|**", &[Type(" ")], "**bold** |");
    check("**bold|**", &[Type(" t")], "**bold t|**");
    check("**bold|**", &[Type(" to")], "**bold to|**");
    check("**bold** |", &[Type("t")], "**bold** t|");
    check("**bold t|**", &[Back], "**bold** |");
    check("**bold t|**", &[Back, Type("u")], "**bold u|**");
}

#[test]
fn a_style_is_turned_on_and_off_for_what_is_typed() {
    check("a |", &[Bold, Type("b c")], "a **b c|**");
    check("a |", &[Bold, Type("b"), Bold, Type(" c")], "a **b** c|");
    check("a |", &[Bold, Em, Type("b")], "a ***b|***");
    check("a |", &[Bold, Bold, Type("b")], "a b|");
    check("**a|**", &[Bold, Type("b")], "**a**b|");
    check("|", &[Em, Type("b")], "*b|*");
}

#[test]
fn a_style_is_put_on_the_words_chosen_and_taken_off() {
    check("One ‹two› three", &[Bold], "One **‹two›** three");
    check("One **‹two›** three", &[Bold], "One ‹two› three");
    check("One‹ two ›three", &[Em], "One‹ *two* ›three");
    check("**One ‹two› three**", &[Bold], "**One** ‹two› **three**");
    check("O‹n›e", &[Em], "O*‹n›*e");
    check("**One** ‹two›", &[Bold], "**One ‹two›**");
    check("‹One\n\n- two›", &[Bold], "**‹One**\n\n- **two›**");
    check("a ‹b [c](x)› d", &[Bold], "a **‹b [c›](x)** d");
    check("‹a *b* c›", &[Em], "*‹a b c›*");
}

// ---- Letters that could be marks ----

#[test]
fn typed_marks_are_letters_until_they_close() {
    let shows = |typed: &'static str, want: &str| {
        let sheet = pressed("|", &[Type(typed)]);
        assert_eq!(sheet.drawn().concat(), want, "{:?}", sheet.text);
    };
    shows("2 * 3 * 4", "2 * 3 * 4");
    shows("a*b*c", "a*b*c");
    shows("snake_case_name", "snake_case_name");
    shows("*so", "*so");
    shows("a [b", "a [b");
    shows("a [b] c", "a [b] c");
    shows("a ~b~ c", "a ~b~ c");
    shows("~~ab~~", "ab");
    shows("a \\* b", "a \\* b");
    shows("<!-- a -->", "<!-- a -->");
    shows("&amp;", "&amp;");
    shows("![a](b)", "![a](b)");
    shows("#a", "#a");
    shows("1986. A", "1986. A");
    shows("|a|", "|a|");
    shows("===", "===");
}

#[test]
fn marks_that_close_become_the_style() {
    check("|", &[Type("a *b*")], "a *b|*");
    check("|", &[Type("a *b* c")], "a *b* c|");
    check("|", &[Type("a _b_ c")], "a _b_ c|");
    check("|", &[Type("a **b c** d")], "a **b c** d|");
    check("|", &[Type("a ***b*** d")], "a ***b*** d|");
    check("|", &[Type("a `b*c` d")], "a `b*c` d|");
    check("|", &[Type("~~b~~.")], "~~b~~.|");
    check("|", &[Type("a [b](c.md) d")], "a [b](c.md) d|");
    check("|", &[Type("a [[b/c]] d")], "a [[b/c]] d|");
    check("|", &[Type("a [[trees/oak]] d")], "a [[trees/oak]] d|");
    check("|", &[Type("**a *b* c**")], "**a *b* c|**");
}

#[test]
fn one_undo_gives_the_typed_marks_back() {
    let mut sheet = pressed("|", &[Type("a **b**")]);
    assert_eq!(sheet.drawn(), ["a b"]);
    let before = sheet.steps.pop().expect("a step");
    assert_eq!(see(&before, before.len())[0].pieces[0].text, "a **b**");
    let mut sheet = pressed("|", &[Type("# ")]);
    let before = sheet.steps.pop().expect("a step");
    let blocks = see(&before, before.len());
    assert_eq!(
        (&blocks[0].kind, &*blocks[0].pieces[0].text),
        (&Kind::Para, "# ")
    );
}

// ---- A paragraph ----

#[test]
fn enter_in_a_paragraph() {
    check("One|", &[Enter], "One\n\n|");
    check("One|\n", &[Enter, Type("x")], "One\n\nx|\n");
    check("One|\n\nTwo", &[Enter], "One\n\n|\n\nTwo");
    check("One| two", &[Enter], "One\n\n|two");
    check("|One", &[Enter], "|\n\nOne");
    check("O|ne", &[Enter], "O\n\n|ne");
    check("**bo|ld** x", &[Enter], "**bo**\n\n**|ld** x");
    check("**bold|**", &[Enter, Type("x")], "**bold**\n\n**x|**");
    check("[a|b](x)", &[Enter], "[a](x)\n\n[|b](x)");
    check("a\nb|c", &[Enter], "a\nb\n\n|c");
    check("‹One› two", &[Enter], "|\n\ntwo");
    check("- a\n\n  b|", &[Enter], "- a\n\n  b\n\n  |");
    check("One|\r\n\r\nTwo", &[Enter], "One\r\n\r\n|\r\n\r\nTwo");
    nothing("One\n\n|", Enter);
}

#[test]
fn the_line_after_enter_is_drawn_while_the_caret_is_there() {
    let sheet = pressed("One|\n\nTwo", &[Enter]);
    assert_eq!(sheet.drawn(), ["One", "", "Two"]);
    assert_eq!(see(&sheet.text, 0).len(), 2);
}

#[test]
fn a_break_in_a_paragraph() {
    check("One|", &[Break], "One  \n|");
    check("One|", &[Break, Type("x")], "One  \nx|");
    check("One| two", &[Break], "One  \n|two");
    check("- a|b", &[Break], "- a  \n  |b");
    check("> a|b", &[Break], "> a  \n> |b");
    check("**a|b**", &[Break], "**a  \n|b**");
    check("# a|b", &[Break], "# a\n\n|b");
    check("One  \n|two", &[Back], "One|two");
    check("*a  \nb|* ", &[Back], "*a*  \n|");
    check("One  \n|two", &[Enter], "One\n\n|two");
    check("One|", &[Break, Enter, Type("x")], "One\n\nx|");
    check("One|", &[Break, Break], "One\n\n|");
    check("One|  \ntwo", &[Delete], "One|two");
}

#[test]
fn a_soft_break_is_deleted_as_a_space() {
    check("One\n|two", &[Back], "One|two");
    check("One|\ntwo", &[Delete], "One|two");
    check("> One\n> |two", &[Back], "> One|two");
    // A second space before it is one more space, not a break.
    let sheet = pressed("One|\ntwo", &[Type("  ")]);
    assert_eq!(sheet.drawn(), ["One   two"]);
}

#[test]
fn back_at_a_paragraphs_start_joins_the_one_before() {
    check("One\n\n|two", &[Back], "One|two");
    check("One|\n\ntwo", &[Delete], "One|two");
    check("One\n\n|", &[Back], "One|");
    check("One\n\n|\n\nTwo", &[Back], "One|\n\nTwo");
    check("One\n\n|\n\nTwo", &[Delete], "One\n\n|Two");
    check("# One\n\n|two\nthree", &[Back], "# One|two three");
    check("- One\n\n|two", &[Back], "- One|two");
    check("- One\n\n  |two", &[Back], "- One|two");
    check("**a**\n\n**|b**", &[Back], "**a|b**");
    nothing("|One", Back);
    nothing("One|", Delete);
}

#[test]
fn back_after_a_table_or_code_goes_to_its_last_place() {
    for (text, last) in [("| a | b |\n\ntwo", 7), ("```\nab\n```\n\ntwo", 6)] {
        let at = text.len() - 3;
        let blocks = see(text, at);
        let on = On {
            text,
            blocks: &blocks,
            read: &see,
        };
        let edit = on.erased(&(at..at), true, Reach::Letter).expect("a move");
        assert_eq!((edit.changes.len(), edit.selected), (0, last..last));
    }
}

#[test]
fn marks_at_a_paragraphs_start_make_a_block() {
    check("|", &[Type("# a")], "# a|");
    check("|", &[Type("### a")], "### a|");
    check("|", &[Type("- a")], "- a|");
    check("|", &[Type("* a")], "* a|");
    check("|", &[Type("1. a")], "1. a|");
    check("|", &[Type("> a")], "> a|");
    check("|", &[Type("```")], "```\n|\n```");
    check("One\n\n|", &[Type("---")], "One\n\n---\n\n|");
    check("|", &[Type("---x")], "---\n\nx|");
    check("|One", &[Type("- ")], "- |One");
    check("|One\ntwo", &[Type("> ")], "> |One\n> two");
    check("- |", &[Type("[ ] a")], "- [ ] a|");
    check("One|", &[Type(" # a")], "One # a|");
    check("1. a\n2. b\n\n|", &[Type("> a")], "1. a\n2. b\n\n> a|");
}

// ---- A heading ----

#[test]
fn enter_in_a_heading() {
    check("# One|", &[Enter], "# One\n\n|");
    check("# One|\ntext", &[Enter, Type("x")], "# One\n\nx|\n\ntext");
    check("# O|ne", &[Enter], "# O\n\n|ne");
    check("# |One", &[Enter], "|\n\n# One");
    check("One|\n===\n\nx", &[Enter], "One\n===\n\n|\n\nx");
    check("# |", &[Enter], "|");
}

#[test]
fn back_at_a_headings_start_makes_it_a_paragraph() {
    check("# |One", &[Back], "|One");
    check("a\n\n## |One\ntext", &[Back], "a\n\n|One\n\ntext");
    check("## |One ##", &[Back], "|One");
    check("## |##", &[Type("a")], "## a|");
    check("|One\n===", &[Back], "|One");
    check("a|\n\n# One", &[Delete], "a|\n\nOne");
}

#[test]
fn a_paragraph_is_made_a_heading_and_back() {
    check("On|e", &[Head(1)], "# On|e");
    check("On|e", &[Head(3)], "### On|e");
    check("# On|e", &[Head(2)], "## On|e");
    check("## On|e", &[Head(2)], "On|e");
    check("a\nb|", &[Head(1)], "# a b|");
    check("‹a\n\nb›", &[Head(2)], "## ‹a\n\n## b›");
    check("One|\n---", &[Head(1)], "# One|");
    nothing("- a|", Head(1));
}

// ---- A list item ----

#[test]
fn enter_in_a_list() {
    check("- a|", &[Enter], "- a\n- |");
    check("- a|", &[Enter, Type("b")], "- a\n- b|");
    check("- a|b\n- c", &[Enter], "- a\n- |b\n- c");
    check("- |a", &[Enter], "- \n- |a");
    check("1. |a", &[Enter], "1. \n2. |a");
    check("* a|", &[Enter], "* a\n* |");
    check("- [x] a|", &[Enter], "- [x] a\n- [ ] |");
    check("> - a|", &[Enter], "> - a\n> - |");
    check("- a|\n  - b", &[Enter], "- a\n- |\n  - b");
    check("- a\n- |", &[Enter], "- a\n\n|");
    check("- a\n  - |", &[Enter], "- a\n- |");
    check("- a\n  - |", &[Enter, Enter], "- a\n\n|");
}

#[test]
fn back_at_an_items_start() {
    check("- a\n- |b", &[Back], "- a\n\n|b");
    check("- a\n  - |b", &[Back], "- a\n- |b");
    check("- |a\n  - b", &[Back], "|a\n- b");
    check("- a\n\n  - |b\n    - c", &[Back], "- a\n\n- |b\n  - c");
    check("- a|\n- b", &[Delete], "- a|\n\nb");
}

#[test]
fn tab_moves_an_item_in_and_out() {
    check("- a\n- b|", &[Tab], "- a\n  - b|");
    check("- a\n- b|\n  - c", &[Tab], "- a\n  - b|\n    - c");
    check("- a\n  - x\n- b|", &[Tab], "- a\n  - x\n  - b|");
    check("- a\n  - b|\n    - c", &[Out], "- a\n- b|\n  - c");
    check("- a\n  - b\n  - c|", &[Out], "- a\n  - b\n- c|");
    check(
        "- a\n  - x\n  1. y\n- b|",
        &[Tab],
        "- a\n  - x\n  1. y\n  2. b|",
    );
    check(
        "1. a\n   - x\n2. b|\n3. c",
        &[Tab],
        "1. a\n   - x\n   - b|\n2. c",
    );
    check("- a\n- ‹b\n- c›", &[Tab], "- a\n  - ‹b\n  - c›");
    check("- a\n- b|\n\n  text", &[Tab], "- a\n  - b|\n\n    text");
    nothing("- a|", Tab);
    nothing("- a|", Out);
    nothing("a|", Tab);
}

#[test]
fn a_list_is_numbered_in_the_same_step() {
    check("1. a|\n2. b\n3. c", &[Enter], "1. a\n2. |\n3. b\n4. c");
    check("1. |a\n2. b", &[Enter], "1. \n2. |a\n3. b");
    check("1) a|\n2) b", &[Enter], "1) a\n2) |\n3) b");
    check("1. a\n2. |b\n3. c", &[Back], "1. a\n\n|b\n\n2. c");
    check("1. |a\n2. b\n3. c", &[Back], "|a\n1. b\n2. c");
    check("1. a\n2. b|\n3. c", &[Tab], "1. a\n   1. b|\n2. c");
    check(
        "1. a\n   1. b|\n   2. x\n2. c",
        &[Out],
        "1. a\n2. b|\n   1. x\n3. c",
    );
    check("1. a‹\n2. b›\n3. c", &[Back], "1. a|\n2. c");
    check("1. a|\n1. b\n1. c", &[Enter], "1. a\n1. |\n1. b\n1. c");
    check(
        "1. a|\n\nx\n\n1. b\n2. c",
        &[Enter],
        "1. a\n2. |\n\nx\n\n1. b\n2. c",
    );
    check("9. a|\n10. b", &[Enter], "9. a\n10. |\n11. b");
}

#[test]
fn a_box_is_ticked() {
    let sheet = Sheet::new("- [ ] a\n- [x] b|");
    let on = On {
        text: &sheet.text,
        blocks: &sheet.blocks,
        read: &see,
    };
    let edit = on.ticked(0, sheet.at.end).expect("a box");
    assert_eq!(edit.apply(&sheet.text), "- [x] a\n- [x] b");
    let edit = on.ticked(1, sheet.at.end).expect("a box");
    assert_eq!(edit.apply(&sheet.text), "- [ ] a\n- [ ] b");
}

// ---- A quote ----

#[test]
fn enter_in_a_quote() {
    check("> a|", &[Enter], "> a\n>\n> |");
    check("> a|", &[Enter, Type("b")], "> a\n>\n> b|");
    check("> a|b\n> c", &[Enter], "> a\n>\n> |b\n> c");
    check("> a\n>\n> |", &[Enter], "> a\n\n|");
    check("> a\n>\n> |\n>\n> b", &[Enter], "> a\n\n|\n\n> b");
    check("> |", &[Enter], "|");
    check("> > a\n> >\n> > |", &[Enter], "> > a\n>\n> |");
}

#[test]
fn back_at_a_quotes_start_leaves_it() {
    check("> |a", &[Back], "|a");
    check("x\n\n> |a\n> b", &[Back], "x\n\n|a\nb");
    check("> |a\n>\n> b", &[Back], "|a\n\n> b");
    check("> a\n>\n> |b", &[Back], "> a|b");
    check("x|\n\n> a", &[Delete], "x|\n\na");
}

// ---- Deleting ----

#[test]
fn deleting_takes_letters_and_the_marks_left_empty() {
    check("One|", &[Back], "On|");
    check("O|ne", &[Delete], "O|e");
    check("aä|", &[Back], "a|");
    check("a **b|** c", &[Back], "a | c");
    check("a **b|** c", &[Back, Type("d")], "a **d|** c");
    check("a [b|](x) c", &[Back], "a | c");
    check("a\\*|b", &[Back], "a|b");
    check("a|\\*b", &[Delete], "a|b");
    check("One two|", &[BackWord], "One |");
    check("One |two x", &[DeleteWord], "One | x");
    check("**a|b**", &[Back], "**|b**");
}

#[test]
fn deleting_across_blocks_joins_what_is_left() {
    check("One ‹two\n\nthree› four", &[Back], "One | four");
    check("# On‹e\n\n- t›wo", &[Back], "# On|wo");
    check("**bo‹ld** x\n\n*a› b*", &[Back], "**bo|** *b*");
    check("a‹b\n\n---\n\nc›d", &[Back], "a|d");
    check("a‹b\n\n```\nx\n```\n\nc›d", &[Back], "a|d");
    check("- a‹b\n- c›d\n  - e", &[Back], "- a|d\n  - e");
    check(
        "- a\n  - b‹b\n- c›d\n  - e",
        &[Back],
        "- a\n  - b|d\n    - e",
    );
    check("a‹b\n\n- c›d\n  - e", &[Back], "a|d\n- e");
    check("One‹\n\ntwo›", &[Type("x")], "Onex|");
    check("‹One\n\ntwo›", &[Back], "|");
}

/// The last letter of a line goes, and with it the line.
/// Styles that overlap are both kept, each in marks of its own.
#[test]
fn a_style_over_part_of_another_keeps_both() {
    check(
        "the ‹big **red› dog** ran",
        &[Em],
        "the *‹big* ***red›* dog** ran",
    );
    check(
        "the **big ‹red** dog› ran",
        &[Em],
        "the **big** ***‹red** dog›* ran",
    );
    check(
        "the ‹big x**red› dog** ran",
        &[Em],
        "the *‹big x**red›*** **dog** ran",
    );
    check("**a ‹b** [c› d](e)", &[Em], "**a** ***‹b** [c› d](e)*");
    check("‹a [b› c](d)", &[Em], "*‹a [b› c](d)*");
    check("x ‹y `co› de` b", &[Bold], "x **‹y `co› de`** b");
    check("*a|b*", &[Paste("*c* d")], "*ac d|b*");
    check("a‹b**c›d**", &[Em], "a‹b**c›d**");
    check("‹**é**n›", &[Bold], "**‹én›**");
}

/// What ends a style is read by what is beside it, in any script.
#[test]
fn a_mark_at_a_styles_edge_leaves_the_style() {
    check("**重要|**的", &[Type("。")], "**重要**。|的");
    check("**bold|**x", &[Type("…")], "**bold**…|x");
    check("|**\"q\" b**", &[Bold, Type("x")], "x|\"**q\" b**");
    check("*>|m*", &[Em, Type("你")], "\\>你|*m*");
    check("**b**|*c*", &[Type("*")], "**b**\\*|*c*");
    check("**é|**n", &[Break, Type("=")], "**é**  \n=|n");
}

#[test]
fn an_address_is_parted_as_words_are() {
    check("<https://b.ex|ample>", &[Enter], "<https://b.ex>\n\n|ample");
    check("<ps|:e>", &[Type(" ")], "ps |:e");
    check("- --|a", &[Enter], "- \\--\n- |a");
}

#[test]
fn a_line_whose_letters_go_is_gone() {
    check("One\nI|", &[Back], "One |");
    check("One\nI|", &[BackWord], "One |");
    check("One\n‹I›", &[Back], "One |");
    check("One\n‹two\n\nx›", &[Back], "One |");
    check("One\nI|", &[Back, Type("x")], "One x|");
    check("- a\n\nu|  ", &[Back], "- a\n\n|");
    check("One\\\nI|", &[Back, Type("x")], "One  \nx|");
    check("a  \n|b c", &[Delete], "a  \n|c");
    check("|r\n==\n\nb", &[Delete, Type("x")], "# x|\n\nb");
}

#[test]
fn lines_hidden_after_a_blank_one_stay() {
    let hidden = "a\n\n|\n\n<!-- hide -->\n\nb";
    nothing(hidden, Delete);
    let hidden = "a‹b\n\n<!-- hide -->\n\nc›d";
    let list = "- x\n- y";
    for key in [Back, Type("z"), Enter, Paste(list), Paste("# x\n\ny")] {
        assert!(after(hidden, &[key]).contains("<!-- hide -->"));
    }
    for key in [
        Back,
        Type("z"),
        Paste(list),
        Paste("# x\n\ny"),
        Paste("```\nx\n```"),
    ] {
        let from = hidden.replace("a‹b", "‹ab");
        assert!(after(&from, &[key]).contains("<!-- hide -->"));
    }
}

// ---- Units ----

#[test]
fn a_unit_is_chosen_and_then_taken_out() {
    check("a [[trees/oak]]| c", &[Back], "a ‹[[trees/oak]]› c");
    check("a |[[trees/oak]] c", &[Delete], "a ‹[[trees/oak]]› c");
    check("a [[trees/oak]]| c", &[BackWord], "a ‹[[trees/oak]]› c");
    check("a [[trees/oak]]| c", &[Back, Back], "a | c");
    check("a ![x](y.png)| c", &[Back], "a ‹![x](y.png)› c");
    check("a ![x](y.png)| c", &[Back, Delete], "a | c");
    check("![x](y.png)\n\n|b", &[Back], "‹![x](y.png)›\n\nb");
    check(
        "| a |\n|---|\n| [[trees/oak]]¦ |",
        &[Back, Back],
        "| a |\n|---|\n| ¦ |",
    );
}

#[test]
fn a_rule_is_chosen_and_then_taken_out() {
    check("a|\n\n---\n\nb", &[Delete], "a\n\n‹---›\n\nb");
    check("a|\n\n---\n\nb", &[Delete, Delete], "a|\n\nb");
    check("a\n\n---\n\n|b", &[Back], "a\n\n‹---›\n\nb");
    check("a\n\n---\n\n|b", &[Back, Back], "a\n\n|b");
    check("---\n\n|b", &[Back, Back], "|b");
    check("a|\n\n---", &[Delete, Delete], "a|");
    check("‹---›", &[Back], "|");
    check("a\n\n‹---›\n\n```\nx\n```", &[Back], "a\n\n```\n|x\n```");
    check(
        "a\n\n‹---›\n\n<!-- n -->\n\nb",
        &[Delete],
        "a|\n\n<!-- n -->\n\nb",
    );
}

#[test]
fn enter_at_a_unit_begins_a_paragraph_after_it() {
    check(
        "a\n\n‹---›\n\nb",
        &[Enter, Type("x")],
        "a\n\n---\n\nx|\n\nb",
    );
    check("‹![x](y.png)›", &[Enter, Type("x")], "![x](y.png)\n\nx|");
    check("![x](y.png)|", &[Enter, Type("x")], "![x](y.png)\n\nx|");
    check("a\n\n‹---›", &[Type("x")], "a\n\nx|");
}

// ---- Code ----

#[test]
fn enter_in_code_keeps_the_indent() {
    check("```\n  ab|\n```", &[Enter], "```\n  ab\n  |\n```");
    check("```\n  a|b\n```", &[Enter], "```\n  a\n  |b\n```");
    check("```\n\tab|\n```", &[Enter], "```\n\tab\n\t|\n```");
    check("```\n |  ab\n```", &[Enter], "```\n \n |  ab\n```");
    check(
        "> ```\n> ab|\n> ```",
        &[Enter, Type("c")],
        "> ```\n> ab\n> c|\n> ```",
    );
    check("```\r\na|\r\n```", &[Enter], "```\r\na\r\n|\r\n```");
    check("```\na‹b\nc›d\n```", &[Enter], "```\na\n|d\n```");
    check("```\nab|\n```", &[Break], "```\nab\n|\n```");
}

#[test]
fn letters_in_code_are_written_as_they_are() {
    check("```\na |\n```", &[Type("*b* ")], "```\na *b* |\n```");
    check("```\n|\n```", &[Type(" "), Type("- ")], "```\n - |\n```");
    check("```\na|\n```", &[Type("`"), Type("x`")], "```\na`x`|\n```");
    check(
        "```\na|c\n```",
        &[Paste("**b**\n\tx")],
        "```\na**b**\n\tx|c\n```",
    );
    check(
        "- a\n\n  ```\n  b|\n  ```",
        &[Paste("c\nd")],
        "- a\n\n  ```\n  bc\n  d|\n  ```",
    );
    check("```\nab|\n```", &[Back], "```\na|\n```");
    check("```\na\n|b\n```", &[Back], "```\na|b\n```");
    check("```\na|\nb\n```", &[Delete], "```\na|b\n```");
    check("```\n\t|b\n```", &[Back], "```\n|b\n```");
    nothing("```\n‹ab›\n```", Bold);
    nothing("```\n‹ab›\n```", Head(1));
}

/// A line that would end the code gets longer fences around it.
#[test]
fn a_fence_typed_in_code_does_not_end_it() {
    check("```\n``|\n```\n\nb", &[Type("`")], "````\n```|\n````\n\nb");
    check(
        "~~~\na|\n~~~",
        &[Paste("\n~~~~\nb")],
        "~~~~~\na\n~~~~\nb|\n~~~~~",
    );
    check("```\n``|", &[Type("`")], "````\n```|");
    check("```\n~~|\n```", &[Type("~")], "```\n~~~|\n```");
}

/// Fences with no line between them get one from what is typed.
#[test]
fn an_empty_fence_gets_a_line() {
    check("```rs|\n```", &[Type("x")], "```rs\nx|\n```");
    check("> ```|\n> ```", &[Type("x")], "> ```\n> x|\n> ```");
    check("```|", &[Type("x")], "```\nx|");
    check("```|\n```", &[Enter, Type("x")], "```\n\nx|\n```");
    check(
        "|",
        &[Type("`"), Type("`"), Type("`"), Type("x")],
        "```\nx|\n```",
    );
}

#[test]
fn backspace_where_code_starts() {
    check("a\n\n```\n|\n```\n\nb", &[Back, Type("x")], "a\n\nx|\n\nb");
    check("a|\n\n```\n```\n\nb", &[Delete], "a|\n\n\n\nb");
    nothing("a\n\n```\n|x\n```", Back);
    nothing("a|\n\n```\nx\n```", Delete);
    check("```\nx\n```\n\n|a", &[Back], "```\nx|\n```\n\na");
    check("```\nx|\n```\n\n# a", &[Delete], "```\nx|\n```\n\na");
}

#[test]
fn tab_in_code_indents() {
    check("```\na|b\n```", &[Tab], "```\na  |b\n```");
    check("```\n  a|b\n```", &[Out], "```\na|b\n```");
    check("```\n\ta|\n```", &[Out], "```\na|\n```");
    check("```\n‹a\n\nb›\n```", &[Tab], "```\n‹  a\n\n  b›\n```");
    check("```\n  ‹a\n b›\n```", &[Out], "```\n‹a\nb›\n```");
    check("```\n‹a\n›b\n```", &[Tab], "```\n‹  a\n›b\n```");
    nothing("```\na|\n```", Out);
}

/// HTML and footnotes are words like any other, with all their letters.
#[test]
fn html_and_footnotes_are_edited_as_text() {
    check("<div>a|</div>", &[Type("x")], "<div>ax|</div>");
    check("<div>|a</div>", &[Back], "<div|a</div>");
    check("a <b>x</b>|", &[Back], "a <b>x</b|");
    check("a[^1|]\n\n[^1]: b", &[Type("2")], "a[^12|]\n\n[^1]: b");
    check("a[^1]\n\n[^1]: b|", &[Type("x")], "a[^1]\n\n[^1]: bx|");
}

/// A place below the last code or table.
#[test]
fn down_from_the_last_code_goes_below_it() {
    let left = |from: &str| {
        let sheet = Sheet::new(from);
        let on = On {
            text: &sheet.text,
            blocks: &sheet.blocks,
            read: &see,
        };
        on.left_below(sheet.at.end)
    };
    let below = |from: &str, to: &str| {
        let mut after = Sheet::new(from);
        after.put(left(from).expect("a place below"));
        assert_eq!(after.shown(), to);
    };
    below("```\nx|\n```", "```\nx\n```\n\n|");
    below("```\nx|\n```\n", "```\nx\n```\n\n|\n");
    below("```\nx|\n```\n\n", "```\nx\n```\n\n|");
    below("```\nx|", "```\nx\n```\n\n|");
    below("| a |\n|---|\n| b¦ |", "| a |\n|---|\n| b |\n\n¦");
    assert!(left("```\nx|\n```\n\n---").is_none(), "it is not the last");
    assert!(left("a|").is_none(), "it is no code");
}

#[test]
fn what_stands_beside_a_table_or_a_list_is_told_apart() {
    check(
        "| a | b |\n|---|---|\n| c | d |\n\n‹---›\n\nx",
        &[Delete],
        "| a | b |\n|---|---|\n| c | d¦ |\n\nx",
    );
    check("a\n\n‹---›\n\n| b |\n|---|", &[Back], "a\n\n| ¦b |\n|---|");
    check("| a¦ |\n|---|", &[Paste(" x")], "| a x¦ |\n|---|");
    check("- a\n- ‹b\n\nc›", &[Tab], "- a\n  - ‹b›\n\nc");
    check("- a\n\n  1\n- |b", &[Tab], "- a\n\n  1\n  - |b");
}

// ---- Hidden lines ----

#[test]
fn a_line_hidden_in_code_is_not_lost() {
    let see = |text: &str, caret: usize| {
        let how = Reading {
            hidden: (text.match_indices("hide"))
                .map(|(at, line)| at..at + line.len())
                .collect(),
            caret: Some(caret),
            ..Reading::default()
        };
        read(text, &how)
    };
    let text = "```\na\nhide\nb\nc\n```\n\nd";
    let blocks = see(text, 0);
    assert_eq!(blocks[0].pieces[0].text, "a\nb\nc");
    let on = On {
        text,
        blocks: &blocks,
        read: &see,
    };
    let at = |words: &str| text.find(words).expect("words there");
    let b = at("b\n");
    assert!(on.erased(&(b..b), true, Reach::Letter).is_none());
    assert!(on.erased(&(5..5), false, Reach::Letter).is_none());
    assert!(on.erased(&(4..b), true, Reach::Letter).is_none());
    assert!(on.erased(&(4..text.len()), true, Reach::Letter).is_none());
    let steps = on.typed(&(b..b), "x", None, TextEdit::Whole);
    assert_eq!(steps[0].apply(text), text.replace("b\n", "xb\n"));
    let c = at("c\n");
    let joined = on.erased(&(c..c), true, Reach::Letter).expect("joined");
    assert_eq!(joined.apply(text), text.replace("b\nc", "bc"));
}

// ---- Tables ----

#[test]
fn enter_in_a_table_goes_down() {
    let table = "| a | b |\n|---|---|\n| c¦ | d |";
    check(
        "| a | b¦ |\n|---|---|\n| c | d |",
        &[Enter],
        "| a | b |\n|---|---|\n| c | d¦ |",
    );
    check(
        table,
        &[Enter, Type("x")],
        "| a | b |\n|---|---|\n| c | d |\n| x¦ |  |",
    );
    check(
        "> | a | b |\n> |---|---|\n> | c | d¦ |\n>\n> e",
        &[Enter, Type("x")],
        "> | a | b |\n> |---|---|\n> | c | d |\n> |  | x¦ |\n>\n> e",
    );
    check("| a¦ |\n|---|\n| b |", &[Break], "| a |\n|---|\n| b¦ |");
}

#[test]
fn tab_in_a_table_goes_from_cell_to_cell() {
    let table = "| a¦ | b |\n|---|---|\n| c | d |";
    check(table, &[Tab], "| a | b¦ |\n|---|---|\n| c | d |");
    check(table, &[Tab, Tab], "| a | b |\n|---|---|\n| c¦ | d |");
    check(table, &[Tab, Tab, Out], "| a | b¦ |\n|---|---|\n| c | d |");
    check(
        table,
        &[Tab, Tab, Tab, Tab, Type("x")],
        "| a | b |\n|---|---|\n| c | d |\n| x¦ |  |",
    );
    nothing(table, Out);
}

#[test]
fn an_edit_stays_in_its_cell() {
    check(
        "| a¦ | b |\n|---|---|",
        &[Type("|")],
        "| a\\|¦ | b |\n|---|---|",
    );
    check("| a `x¦y` |\n|---|", &[Type("|")], "| a `x\\|¦y` |\n|---|");
    check("| a¦ |\n|---|", &[Type(" "), Type("b")], "| a b¦ |\n|---|");
    check(
        "| a¦ |\n|---|",
        &[Paste("b\n\n**c**")],
        "| ab **c¦** |\n|---|",
    );
    check("| ‹a› |\n|---|", &[Bold], "| **‹a›** |\n|---|");
    check(
        "| **a¦ |\n|---|",
        &[Type("*"), Type("*")],
        "| **a¦** |\n|---|",
    );
    check("a\\|b¦|c\n-|-", &[Back], "a\\|¦|c\n-|-");
    nothing("| a | ¦b |\n|---|---|", Back);
    nothing("| a¦ | b |\n|---|---|", Delete);
    nothing("a\n\n| ¦b |\n|---|", Back);
    nothing("a¦\n\n| b |\n|---|", Delete);
    nothing("| a¦ |\n|---|", Head(1));
    check("| b |\n|---|\n\n¦a", &[Back], "| b¦ |\n|---|\n\na");
}

// ---- Choices that end inside code or a table ----

#[test]
fn a_choice_into_code_or_a_table_joins_nothing() {
    check("a‹b\n\n```\nx›y\n```", &[Back], "a|\n\n```\ny\n```");
    check("a‹b\n\n```\nx›y\n```", &[Type("c")], "ac|\n\n```\ny\n```");
    check(
        "a‹b\n\n```\nx›y\n```",
        &[Paste("c\n\nd")],
        "ac\n\nd|\n\n```\ny\n```",
    );
    check("```\nx‹y\n```\n\na\n\nb›c", &[Back], "```\nx|\n```\n\nc");
    check("```\nx‹y\n```\n\nabc›", &[Back], "```\nx|\n```");
    check("```\nx‹y\n```\n\nabc›", &[Enter], "```\nx\n|\n```");
    check("```\nx‹y\n```\n\na›b", &[Type("z")], "```\nxz|\n```\n\nb");
    let table = "| a | b |\n|---|---|\n| c | d |";
    let cleared = check_text(&format!("x‹y\n\n{}", table.replace("c", "c›")));
    assert_eq!(cleared, "x\n\n|  |  |\n|---|---|\n|  | d |");
    let cleared = check_text("| a‹1 | b2 |\n|---|---|\n| c›3 | d |");
    assert_eq!(cleared, "| a |  |\n|---|---|\n| 3 | d |");
    check("a‹b\n\n| c |\n|---|\n\nd›e", &[Back], "a|e");
}

/// The text once what is chosen in it is deleted.
fn check_text(from: &str) -> String {
    let mut sheet = Sheet::new(from);
    assert!(sheet.press(&Back), "{from:?} stayed");
    sheet.text
}

// ---- Pasting ----

#[test]
fn pasted_blocks_split_the_words_they_come_into() {
    let two = "a\n\nb";
    check("One| two", &[Paste("- a\n- b")], "One\n\n- a\n- b| two");
    check("One| two", &[Paste("# H\n\nb")], "One\n\n# H\n\nb| two");
    check("- One| two", &[Paste(two)], "- Onea\n\n  b| two");
    check("# One| two", &[Paste(two)], "# Onea\n\nb| two");
    check("|One", &[Paste(two)], "a\n\nb|One");
    check("|One", &[Paste("# a\n\n- b")], "# a\n\n- b|One");
    check("One\n\n|\n\nTwo", &[Paste("- b")], "One\n\n- b|\n\nTwo");
    check("# |", &[Paste(two)], "a\n\nb|");
    let list = "1. a\n2. b|\n3. c";
    check(list, &[Paste("4. x\n5. y")], "1. a\n2. bx\n3. y|\n4. c");
}

#[test]
fn blocks_pasted_where_an_item_begins() {
    check("- |", &[Paste("a\nb")], "- a\n  b|");
    check("- |", &[Paste("# H\n\nt")], "# H\n\nt|");
    check(
        "- a|\n  - b",
        &[Paste("```\nx\n```")],
        "- a\n\n  ```\n  x\n  ```\n\n  |\n  - b",
    );
    check("- a\n- |b", &[Paste("# H")], "- a\n- # H|b");
    check("- a\n- |b", &[Paste("# H\n\nt")], "- a\n# H\n\nt|\n\n- b");
}

/// An item goes on holding what follows a quote in it.
#[test]
fn a_paragraph_leaves_its_quote_and_stays_in_the_item() {
    check("- a\n\n  > |q\n\n  more", &[Back], "- a\n\n  |q\n\n  more");
    check("d|\n> e\n\n\n3", &[Delete], "d|\n\ne\n\n\n3");
}

/// What an input method composes is all of it and nothing else, a unit
/// before it too.
#[test]
fn what_is_composed_is_marked_and_no_more() {
    for (from, want) in [
        ("see ![pic](a.png)|", "see ![pic](a.png)你|"),
        ("[[trees/oak]]|", "[[trees/oak]]你|"),
        ("x  y‹\n\nz›", "x  y你|"),
        ("**é|**", "**é你|**"),
        ("a|", "a你|"),
        ("```\na\n\tb|\n```", "```\na\n\tb你|\n```"),
        (
            "| a | [[trees/oak]]¦ |\n|---|---|",
            "| a | [[trees/oak]]你¦ |\n|---|---|",
        ),
    ] {
        let mut sheet = Sheet::new(from);
        let mut bytes = sheet.at.clone();
        for composed in ["n", "ni", "你"] {
            let text = sheet.text.clone();
            let blocks = std::mem::take(&mut sheet.blocks);
            let on = On {
                text: &text,
                blocks: &blocks,
                read: &see,
            };
            let edit = on.composed(&bytes, composed, None, TextEdit::Join);
            sheet.put(edit.expect("composed"));
            assert_eq!(&sheet.text[sheet.at.clone()], composed, "{from:?}");
            bytes = sheet.at.clone();
        }
        sheet.at = bytes.end..bytes.end;
        assert_eq!(sheet.shown(), want,);
    }
}

/// A list its writer numbered out of order keeps its numbers.
#[test]
fn a_list_out_of_order_stays_so() {
    let list = "1. a\n5. b|\n9. c";
    check(list, &[Type("x")], "1. a\n5. bx|\n9. c");
    check(list, &[Enter], "1. a\n5. b\n6. |\n9. c");
}

#[test]
fn a_quotes_lines_go_with_the_words_they_join() {
    check("On‹e\n\n> tw›o\n> three\n", &[Back], "On|o\nthree\n");
    check("> on‹e\n\ntw›o\nthree", &[Back], "> on|o\n> three");
}

#[test]
fn a_task_goes_into_the_list_above_as_what_it_was() {
    check("- [ ] a\n- |b", &[Tab], "- [ ] a\n  - |b");
    check("- [x] |a", &[Enter], "- [ ] \n- [x] |a");
    check(
        "- a\n  1. b\n    - c\n- |d",
        &[Tab],
        "- a\n  1. b\n    - c\n  2. |d",
    );
}

#[test]
fn a_blank_line_is_deleted_but_not_what_is_hidden_after_it() {
    check("a\n\n|\n\nb", &[Delete], "a\n\n|b");
    let hidden = "a\n\n|\n\n<!-- hide -->\n\nb";
    assert!(after(hidden, &[Delete]).contains("<!-- hide -->\n\nb"));
}

#[test]
fn pasted_text_is_read_as_markdown() {
    check("a |b", &[Paste("**c** d")], "a **c** d|b");
    check("a |b", &[Paste("- c")], "a - c|b");
    check("|", &[Paste("# T\n\n- a\n- b")], "# T\n\n- a\n- b|");
    check("One| two", &[Paste("x\n\ny")], "Onex\n\ny| two");
    check("- a|\n- d", &[Paste("- b\n- c")], "- ab\n- c|\n- d");
    check(
        "> a|",
        &[Paste("b\n\n```\nx\n```")],
        "> ab\n>\n> ```\n> x\n> ```\n>\n> |",
    );
    check("a|", &[Paste(" b ")], "a b |");
    check(">|m", &[Paste("- x\n  - y")], "> - x\n>   - y|m");
    check("|", &[Paste("a\r\nb")], "a\nb|");
    check("‹One› two", &[Paste("x")], "x| two");
}

// ---- What must hold for any edit ----

struct Seeded(u64);

impl Seeded {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn of<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }
}

const PIECES: [&str; 39] = [
    "One two",
    "**bold** and",
    "*em*",
    "***both***",
    "a `co de` b",
    "[words](to.md)",
    "[[trees/oak]]",
    "[[a/b|name]]",
    "\\*not\\*",
    "~~gone~~",
    "2 * 3",
    "snake_case",
    "__b__ _e_",
    "ä ö 日本",
    "https://a.example/b",
    "x  \ny",
    "soft\nbreak",
    "# Head",
    "## Head ##",
    "- item",
    "- [x] done",
    "1. first",
    "2. second",
    "  - inner",
    "> quote",
    "> - in it",
    "```\ncode *x*\n```",
    "```\n```",
    "~~~rs\n  in\n\n\tx |\n~~~",
    "> ```\n> quoted\n> ```",
    "- a\n\n  ```\n  in\n  ```",
    "| a | b |\n|---|---|\n| c | d |",
    "a\\|b|`c`\n-|-\n[[trees/oak]]|**d**",
    "> | q |\n> |---|\n> |  |",
    "| a | b |\n|---|---|\n| c |",
    "---",
    "***",
    "<!-- note -->",
    "<!-- hide -->",
];

fn made_up(seeded: &mut Seeded) -> String {
    let mut text = String::new();
    for _ in 0..1 + seeded.below(6) {
        text += seeded.of(&PIECES);
        text += seeded.of(&["\n\n", "\n\n", "\n", " ", "\n\n\n"]);
    }
    text
}

/// Rather than moving what stands beside it into an item, or out of one,
/// an edit is not made.
#[test]
fn what_is_beside_an_edit_stays_where_it_stands() {
    nothing("|\n  a", Paste("- x\n- y"));
    nothing("- > ‹q\n\np›\n\n  r", Type("x"));
}

/// Lines of `was` outside the ones between the first and last change are
/// there byte for byte, but for numbers and indents of lists.
fn untouched(was: &str, edit: &Edit) -> Result<(), String> {
    for (r, _) in edit.changes.iter().skip(1) {
        let gone = &was[r.clone()];
        let is_lead = gone
            .chars()
            .all(|c| c.is_ascii_digit() || " .)".contains(c));
        if !is_lead {
            return Err(format!("{gone:?} went from beside the edit"));
        }
    }
    Ok(())
}

#[test]
fn a_letter_typed_or_deleted_anywhere_changes_no_other() {
    let mut seeded = Seeded(0x9e37_79b9_7f4a_7c15);
    let (mut done, mut none) = (0, 0);
    for _ in 0..1500 {
        let text = made_up(&mut seeded);
        let at = text.floor_char_boundary(seeded.below(text.len() + 1));
        let blocks = see(&text, at);
        let Some(b) = blocks
            .iter()
            .find(|b| b.bytes.start <= at && at <= b.bytes.end)
        else {
            continue;
        };
        if matches!(b.kind, Kind::Front | Kind::Rule) {
            continue;
        }
        let cell = b.pieces.iter().rposition(|p| p.bytes.start <= at);
        let cell = cell.unwrap_or(0);
        let p = &b.pieces[cell];
        let i = p.at(at);
        let at = p.place(i);
        let on = On {
            text: &text,
            blocks: &blocks,
            read: &see,
        };
        let typed = *seeded.of(&[
            "x", "é", "*", "_", "`", "[", "]", "#", "-", ">", "|", "~", "(", ")", " ", ".", "1",
            "\\", "!", "<",
        ]);
        let steps = on.typed(&(at..at), typed, None, TextEdit::Whole);
        let Some(edit) = steps.first() else {
            if typed != " " {
                none += 1;
                println!("{typed:?} at {at} of {text:?} did nothing");
            }
            continue;
        };
        done += 1;
        let new = edit.apply(&text);
        let mut words = p.text.clone();
        words.insert_str(i, typed);
        let n = blocks.iter().position(|o| o == b).expect("it is one");
        let now = edit
            .blocks
            .iter()
            .find(|b| b.bytes.start <= edit.selected.end && edit.selected.end <= b.bytes.end);
        let now = now.expect("the block typed in");
        let plain = |s: &str| {
            s.split([' ', '\n'])
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(
            plain(&now.pieces[cell].text),
            plain(&words),
            "{typed:?} at {at} of {text:?} is {new:?}"
        );
        // The text's own bytes are all still there, in order.
        let (r, with) = &edit.changes[0];
        let marks = |s: &str| {
            s.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        };
        let mut kept = marks(with);
        if let Some(n) = kept.find(typed) {
            kept.replace_range(n..n + typed.len(), "");
        }
        assert_eq!(
            marks(&text[r.clone()]).len(),
            kept.len(),
            "{typed:?} at {at} of {text:?} is {new:?}"
        );
        untouched(&text, edit).unwrap_or_else(|e| panic!("{e}: {typed:?} at {at} of {text:?}"));
        for (o, was) in blocks
            .iter()
            .enumerate()
            .filter(|(o, b)| *o != n && b.pieces.iter().any(|p| !p.text.is_empty()))
        {
            let same = |b: &Block| {
                b.pieces
                    .iter()
                    .map(|p| &p.text)
                    .eq(was.pieces.iter().map(|p| &p.text))
            };
            assert!(
                edit.blocks.iter().any(same),
                "block {o} of {text:?} in {new:?}"
            );
        }
    }
    println!("{done} typed, {none} did nothing");
    assert!(
        none * 100 <= done,
        "{none} of {done} letters could not be typed"
    );
}

/// What a key does in code, in a cell or at a rule leaves every byte
/// outside of it.
#[test]
fn a_key_in_code_or_a_cell_changes_no_byte_outside() {
    let mut seeded = Seeded(0x0f1e_2d3c_4b5a_6978);
    let keys = [
        Type("x"),
        Type("|"),
        Type("`"),
        Type("*"),
        Type(" "),
        Paste("p\n|q"),
        Enter,
        Back,
        Delete,
        BackWord,
        DeleteWord,
        Tab,
        Out,
        Bold,
        Head(1),
    ];
    let mut done = [0; 3];
    for _ in 0..4000 {
        let text = made_up(&mut seeded);
        let blocks = see(&text, 0);
        if blocks.is_empty() {
            continue;
        }
        let b = seeded.of(&blocks).clone();
        let kind = match b.kind {
            Kind::Code(_) => 0,
            Kind::Table(_) => 1,
            Kind::Rule => 2,
            _ => continue,
        };
        let p = seeded.of(&b.pieces);
        let at = p.place(p.text.floor_char_boundary(seeded.below(p.text.len() + 1)));
        let blocks = see(&text, at);
        let mut sheet = Sheet::new("|");
        (sheet.text, sheet.at, sheet.blocks) = (text.clone(), at..at, blocks);
        let before = sheet.shown();
        let key = seeded.of(&keys);
        // At the edge of code or a table the key is the next block's.
        let is_end = p.bytes.end == b.pieces.last().map_or(0, |p| p.bytes.end)
            && at == p.place(p.text.len());
        if is_end && matches!(key, Delete | DeleteWord) {
            continue;
        }
        if !sheet.press(key) || sheet.text == text {
            continue;
        }
        done[kind] += 1;
        let own = match (kind, key) {
            (1, Enter | Tab) => b.bytes.end..b.bytes.end,
            (1, _) => p.bytes.start..p.bytes.end.max(at),
            _ => b.bytes.clone(),
        };
        let now = sheet.shown();
        let (head, tail) = (&text[..own.start], &text[own.end..]);
        assert!(sheet.text.starts_with(head), "{before:?}\n became {now:?}");
        assert!(sheet.text.ends_with(tail), "{before:?}\n became {now:?}");
        // A letter is itself and nothing else, but on fences without a line.
        let has_line = text[b.bytes.start..at].contains('\n');
        if let (0, Type(typed @ ("x" | "|" | "*" | " ")), true) = (kind, key, has_line) {
            let mut with = text.clone();
            with.insert_str(at, typed);
            assert_eq!(sheet.text, with, "{before:?}");
        }
    }
    println!("{done:?} in code, tables and at rules");
    assert!(done[0] > 100 && done[1] > 100, "{done:?}");
}

#[test]
fn many_keys_on_end_keep_the_page_whole() {
    let mut seeded = Seeded(0x2545_f491_4f6c_dd1d);
    let keys = [
        Type("a"),
        Type("b "),
        Type("*"),
        Type("`"),
        Type("_"),
        Type("- "),
        Type("1. "),
        Type("[x](y)"),
        Enter,
        Enter,
        Break,
        Back,
        Back,
        Delete,
        BackWord,
        DeleteWord,
        Tab,
        Out,
        Bold,
        Em,
        Head(1),
        Head(2),
        Paste("**c** d"),
        Paste("- x\n- y"),
        Paste("p\n\nq"),
    ];
    for _ in 0..300 {
        let mut text = made_up(&mut seeded);
        let at = text.floor_char_boundary(seeded.below(text.len() + 1));
        text.insert(at, '\u{1}');
        let mut sheet = Sheet::new(&text.replace('\u{1}', "¦"));
        for _ in 0..12 {
            let (a, z) = (
                seeded.below(sheet.text.len() + 1),
                seeded.below(sheet.text.len() + 1),
            );
            if seeded.below(3) == 0 {
                let a = sheet.text.floor_char_boundary(a);
                let z = sheet.text.floor_char_boundary(z);
                let z = if seeded.below(2) == 0 { a } else { z };
                sheet.at = snap(&sheet.blocks, a.min(z))..snap(&sheet.blocks, a.max(z));
                sheet.next = None;
                sheet.blocks = see(&sheet.text, sheet.at.end);
            }
            let key = seeded.of(&keys);
            let was = sheet.shown();
            let texts = sheet.drawn();
            let chosen = sheet.text[sheet.at.clone()].to_string();
            sheet.press(key);
            let now = sheet.shown();
            // No key loses words that were not chosen, but the deleting ones.
            if !matches!(key, Back | Delete | BackWord | DeleteWord) {
                let letters = |s: &str| s.chars().filter(|c| c.is_alphabetic()).count();
                let (had, has) = (letters(&texts.concat()), letters(&sheet.drawn().concat()));
                let gone = letters(&chosen);
                assert!(has + gone >= had, "{was:?}\n became {now:?}");
            }
        }
    }
}

/// The place a caret put near a byte takes.
fn snap(blocks: &[Block], at: usize) -> usize {
    let Some(b) = blocks.iter().find(|b| at <= b.bytes.end) else {
        return blocks.last().map_or(0, |b| place(b, usize::MAX));
    };
    place(b, at)
}

fn place(b: &Block, at: usize) -> usize {
    let p = b
        .pieces
        .iter()
        .find(|p| at <= p.bytes.end)
        .or(b.pieces.last());
    p.map_or(b.bytes.start, |p| p.place(p.at(at)))
}

/// The letters drawn but for spaces, each with its styles; and how many of
/// them stand before a byte.
fn styled(blocks: &[Block]) -> Vec<(char, Vec<u8>, usize)> {
    let mut letters = vec![];
    for p in blocks.iter().flat_map(|b| &b.pieces) {
        for (n, c) in p.text.char_indices().filter(|(_, c)| !c.is_whitespace()) {
            let own = |s: &&Span| s.whole != s.inside && s.drawn.contains(&n);
            let kind = |s: &Span| match s.style {
                Style::Bold => 0,
                Style::Em => 1,
                Style::Code => 2,
                Style::Struck => 3,
                _ => 4,
            };
            let mut styles: Vec<u8> = p.spans.iter().filter(own).map(kind).collect();
            styles.sort_unstable();
            styles.dedup();
            let end = p.own(n).map_or(p.bytes.end, |own| own.end);
            letters.push((c, styles, end));
        }
    }
    letters
}

/// What no key does to the letters it is not about: lose one, or a style of
/// one.
#[test]
fn no_key_changes_other_letters_or_their_styles() {
    let mut seeded = Seeded(0x5851_f42d_4c95_7f2d);
    let keys = [
        Type("a"),
        Type("é"),
        Type("日"),
        Enter,
        Break,
        Back,
        Delete,
        Tab,
        Out,
        Head(2),
        Bold,
        Em,
    ];
    let mut done = 0;
    for _ in 0..3000 {
        let text = made_up(&mut seeded);
        let blocks = see(&text, 0);
        if blocks.is_empty() {
            continue;
        }
        let places = [0, 0].map(|_| {
            let b = seeded.of(&blocks);
            let p = seeded.of(&b.pieces);
            p.place(p.text.floor_char_boundary(seeded.below(p.text.len() + 1)))
        });
        let (a, z) = (places[0].min(places[1]), places[0].max(places[1]));
        let key = seeded.of(&keys);
        let mut sheet = Sheet::new("|");
        let is_caret = seeded.below(2) == 0 && !matches!(key, Back | Delete | Bold | Em);
        (sheet.text, sheet.at) = (text.clone(), a..if is_caret { a } else { z });
        sheet.blocks = see(&text, sheet.at.end);
        let (before, at, was) = (sheet.shown(), sheet.at.clone(), styled(&sheet.blocks));
        if at.is_empty() && !is_caret || !sheet.press(key) || sheet.text == text {
            continue;
        }
        done += 1;
        assert!(
            hidden(&sheet.text).len() >= hidden(&text).len(),
            "{before:?}\n became {:?}",
            sheet.shown()
        );
        let count = |at: usize| was.iter().filter(|l| l.2 <= at).count();
        let is_table = |b: &Block| {
            matches!(b.kind, Kind::Table(_)) && b.bytes.start <= at.start && at.end <= b.bytes.end
        };
        let is_blank = |b: &Block| b.kind == Kind::Para && b.pieces[0].text.is_empty();
        let is_none = |b: &Block| b.kind == Kind::Rule || is_blank(b);
        let is_beside = |b: &Block| b.bytes.start <= at.start && at.start <= b.bytes.end;
        if matches!(key, Type(_) | Bold | Em)
            && at.is_empty()
            && !blocks.iter().any(|b| is_none(b) && is_beside(b))
        {
            let stand = |blocks: &[Block]| {
                let kind = |b: &Block| (std::mem::discriminant(&b.kind), b.quotes, b.depth);
                let shown = blocks.iter().filter(|b| !is_blank(b));
                shown.map(kind).collect::<Vec<_>>()
            };
            let (now, was) = (stand(&sheet.blocks), stand(&blocks));
            assert_eq!(now, was, "{before:?}\n became {:?}", sheet.shown());
        }
        // The quotes and the items each block stands in: those before the
        // edit keep them whatever the key, and so do all when it is in one.
        let within = |blocks: &[Block]| {
            let shown = blocks.iter().filter(|b| !is_blank(b));
            shown.map(|b| (b.quotes, b.depth)).collect::<Vec<_>>()
        };
        let (had, has) = (within(&blocks), within(&sheet.blocks));
        let shown: Vec<&Block> = blocks.iter().filter(|b| !is_blank(b)).collect();
        let first = shown.partition_point(|b| b.bytes.end < at.start);
        let says = || format!("{before:?}\n became {:?}", sheet.shown());
        assert_eq!(has.get(..first), Some(&had[..first]), "{}", says());
        let is_in_one = (shown.get(first)).is_some_and(|b| {
            b.bytes.start <= at.start
                && at.end <= b.bytes.end
                && !b.pieces.iter().all(|p| p.text.is_empty())
        });
        if matches!(key, Tab | Out) {
            let quotes = |of: &[(usize, usize)]| of.iter().map(|b| b.0).collect::<Vec<_>>();
            assert_eq!(quotes(&has), quotes(&had), "{}", says());
        } else if is_in_one {
            // Enter makes two of it, and one emptied is not drawn.
            let (mut two, mut none) = (had.clone(), had.clone());
            two.insert(first, had[first]);
            none.remove(first);
            assert!(has == had || has == two || has == none, "{}", says());
        }
        let own = |l: &(char, Vec<u8>, usize)| (l.0, l.1.clone());
        let mut want: Vec<(char, Vec<u8>)> = was.iter().map(own).collect();
        let mut now: Vec<(char, Vec<u8>)> = styled(&sheet.blocks).iter().map(own).collect();
        match key {
            Enter | Break if blocks.iter().any(is_table) => {}
            Type(_) | Enter | Break | Back | Delete => {
                drop(want.drain(count(at.start)..count(at.end)));
            }
            _ => {}
        }
        if let Type(_) = key {
            now.remove(count(at.start));
        }
        if let Bold | Em = key {
            let style = u8::from(matches!(key, Em));
            let chosen = count(at.start)..count(at.end);
            let is_on = |l: &(char, Vec<u8>)| l.1.contains(&style);
            // All that can be are alike now; the others are as they were.
            for (n, (was, now)) in want.iter_mut().zip(&mut now).enumerate() {
                if chosen.contains(&n) || is_on(was) != is_on(now) {
                    was.1.retain(|s| *s != style);
                    now.1.retain(|s| *s != style);
                }
            }
        }
        assert_eq!(now, want, "{before:?}\n became {:?}", sheet.shown());
    }
    assert!(done > 1500, "{done}");
}

/// What is chosen anywhere can be made bold, and plain again.
#[test]
fn any_words_can_be_styled() {
    let mut seeded = Seeded(0x1234_5678_9abc_def1);
    let (mut done, mut not) = (0, 0);
    for _ in 0..1000 {
        let text = made_up(&mut seeded);
        let blocks = see(&text, 0);
        if blocks.is_empty() {
            continue;
        }
        let b = seeded.of(&blocks);
        if !matches!(b.kind, Kind::Para | Kind::Heading(_) | Kind::Item(_)) {
            continue;
        }
        let p = &b.pieces[0];
        let mut ends =
            [0, 0].map(|_| p.place(p.text.floor_char_boundary(seeded.below(p.text.len() + 1))));
        ends.sort_unstable();
        let mut sheet = Sheet::new("|");
        (sheet.text, sheet.at) = (text.clone(), ends[0]..ends[1]);
        sheet.blocks = see(&text, ends[1]);
        let drawn = sheet.drawn();
        let is_word =
            |l: &(char, Vec<u8>, usize)| l.0.is_alphanumeric() && ends[0] < l.2 && l.2 <= ends[1];
        if !styled(&blocks).iter().any(is_word) {
            continue;
        }
        let before = sheet.shown();
        // Those of the chosen letters `like` that, and whether each is bold.
        let is_bold = |sheet: &Sheet, like: fn(char) -> bool| {
            let chosen = sheet.at.clone();
            let mut letters = styled(&sheet.blocks);
            letters.retain(|l| chosen.start < l.2 && l.2 <= chosen.end && like(l.0));
            letters
                .iter()
                .map(|l| l.1.contains(&0))
                .collect::<Vec<bool>>()
        };
        let was = is_bold(&sheet, |_| true);
        sheet.press(&Bold);
        assert_eq!(
            sheet.drawn(),
            drawn,
            "{before:?} became {:?}",
            sheet.shown()
        );
        if sheet.text != text {
            // On for all of them, or off if all had it.
            let off = was.iter().all(|bold| *bold);
            // A mark is read by what is beside it, and may not fit there.
            let now = is_bold(&sheet, char::is_alphanumeric);
            let is_right = now.iter().all(|bold| *bold != off);
            assert!(is_right, "{before:?} became {:?}", sheet.shown());
        }
        match sheet.text == text {
            true => {
                not += 1;
                println!("{before:?} stayed");
            }
            false => done += 1,
        }
    }
    println!("{done} styled, {not} stayed");
    assert!(not * 50 <= done, "{not} of {done} stayed as they were");
}

// ---- From the review of typing ----

#[test]
fn an_edit_in_code_changes_nothing_around_it() {
    // Code has no styles, so a letter typed there as bold is plain.
    let text = "x (a `co|de` b)\n\ny";
    check(text, &[Bold, Type("a")], "x (a `coa|de` b)\n\ny");
    check(
        "- a `co|de` b\n- c",
        &[Paste("**c**")],
        "- a `coc|de` b\n- c",
    );
}

#[test]
fn a_choice_into_what_an_item_holds_goes() {
    for inside in ["```\n  a›b\n  ```", "| a›b | c |\n  |---|---|\n  | c | d |"] {
        let left = inside.replace("a›", "").replace("\n  ", "\n");
        let text = format!("p ‹t\n\n- i\n\n  {inside}\n\n  e\n\nf");
        let mut sheet = Sheet::new(&text);
        assert!(sheet.press(&Back), "{text:?}");
        assert_eq!(
            sheet.shown().replace('¦', "|"),
            format!("p |\n\n{left}\n\ne\n\nf")
        );
        let typed = after(&text, &[Type("x")]).replace('¦', "|");
        assert_eq!(typed, format!("p x|\n\n{left}\n\ne\n\nf"));
    }
    // What an item is chosen from holds it now.
    check(
        "- ‹a\n- i\n\n  ```\n  x›y\n  ```",
        &[Type("b")],
        "- b|\n\n  ```\n  y\n  ```",
    );
}

#[test]
fn code_pasted_in_an_empty_item_is_in_it() {
    check(
        "- |",
        &[Paste("```\nz\n```"), Type("a")],
        "- \n  ```\n  z\n  ```\n\n  a|",
    );
    check(
        "1. a\n2. |\n3. c",
        &[Paste("```\nz\n```")],
        "1. a\n2. \n   ```\n   z\n   ```\n\n   |\n3. c",
    );
}

#[test]
fn down_leaves_a_table_after_a_space() {
    let mut sheet = Sheet::new("| a | b |\n|---|---|\n| c | d¦ |");
    sheet.press(&Type(" "));
    let blocks = sheet.blocks.clone();
    let on = On {
        text: &sheet.text,
        blocks: &blocks,
        read: &see,
    };
    let edit = on.left_below(sheet.at.end).expect("a paragraph after it");
    assert!(edit.apply(&sheet.text).ends_with("|\n\n"));
}

#[test]
fn stars_that_would_be_marks_stay_the_letters_typed() {
    let sheet = pressed("a|", &[Type("*b*")]);
    assert_eq!(sheet.drawn(), ["a*b*"]);
}

/// A paragraph after a list does not move into the last item by the spaces
/// it is left to begin with, nor one pasted in a quoted item out of it.
#[test]
fn what_is_edited_keeps_its_quotes_and_its_level() {
    check("- a\n\n|x\tb", &[Delete], "- a\n\n|b");
    check("- a\n\n‹x›  b", &[Back], "- a\n\n|b");
    check(">- a|", &[Paste("p\n\nq")], ">- ap\n>\n>   q|");
}

/// A style that Markdown cannot write there goes, where it is seen.
#[test]
fn a_style_that_cannot_be_written_goes() {
    check("See |**`code`**", &[Back], "See|`code`");
}
