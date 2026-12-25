//! What each key does, cell by cell, on made-up texts. A `|` is the caret;
//! `‹` and `›` are the ends of a selection.

use super::super::undo::TextEdit;
use super::edit::{Edit, On, Reach};
use super::map::{Block, Kind, Reading, Style, read};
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

fn see(text: &str, caret: usize) -> Vec<Block> {
    let name = |target: &str| (target == "trees/oak").then(|| "The Oak".to_string());
    let how = Reading {
        names: Some(&name),
        caret: Some(caret),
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
        let at = match take('|') {
            Some(at) => at..at,
            None => take('‹').expect("a caret")..take('›').expect("an end"),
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
            text.insert(self.at.start, '|');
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
    check("[[a/o|k]]", &[Type("a")], "[[a/ok|oa|k]]");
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
    check("a [[trees/oak]]| c", &[Back], "a | c");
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
    nothing("a‹b\n\n```\nx›y\n```", Back);
}

#[test]
fn a_rule_is_taken_out() {
    check("a|\n\n---\n\nb", &[Delete], "a|\n\nb");
    check("---\n\n|b", &[Back], "|b");
    check("a|\n\n---", &[Delete], "a|");
    check("a\n\n---\n\n|b", &[Back], "a\n\n|b");
    check("a|\n\n---\n\nb", &[Delete], "a|\n\nb");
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
    let hidden = "a\n\n|\n\n<!-- x -->\n\nb";
    assert!(after(hidden, &[Delete]).contains("<!-- x -->\n\nb"));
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

const PIECES: [&str; 30] = [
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
    "| a | b |\n|---|---|\n| c | d |",
    "---",
    "<!-- note -->",
];

fn made_up(seeded: &mut Seeded) -> String {
    let mut text = String::new();
    for _ in 0..1 + seeded.below(6) {
        text += seeded.of(&PIECES);
        text += seeded.of(&["\n\n", "\n\n", "\n", " ", "\n\n\n"]);
    }
    text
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
        if matches!(
            b.kind,
            Kind::Table(_) | Kind::Code(_) | Kind::Front | Kind::Rule
        ) {
            continue;
        }
        let p = &b.pieces[0];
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
            plain(&now.pieces[0].text),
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
            .filter(|(o, b)| *o != n && !b.pieces[0].text.is_empty())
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
        let mut sheet = Sheet::new(&text.replace('|', "¦").replace('\u{1}', "|"));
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

/// What is chosen anywhere can be made bold, and plain again.
#[test]
fn any_words_can_be_styled() {
    let mut seeded = Seeded(0x1234_5678_9abc_def1);
    let (mut done, mut not) = (0, 0);
    for _ in 0..1000 {
        let text = made_up(&mut seeded);
        let blocks = see(&text, 0);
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
        if text[sheet.at.clone()].trim().is_empty() {
            continue;
        }
        let before = sheet.shown();
        sheet.press(&Bold);
        assert_eq!(
            sheet.drawn(),
            drawn,
            "{before:?} became {:?}",
            sheet.shown()
        );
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
