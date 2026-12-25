use super::*;
use std::ops::Range;
use std::time::Instant;

fn plain(text: &str) -> Vec<Block> {
    read(text, &Reading::default())
}

/// As the Brain reads: `[[birch]]` is a page with a title.
fn wiki(text: &str) -> Vec<Block> {
    let names = |slug: &str| (slug == "birch").then(|| "The birch".to_string());
    read(
        text,
        &Reading {
            names: Some(&names),
            ..Reading::default()
        },
    )
}

/// The one piece of a text of one block.
fn one(text: &str) -> Piece {
    let mut blocks = wiki(text);
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    assert_eq!(blocks[0].pieces.len(), 1);
    blocks.remove(0).pieces.remove(0)
}

fn words(text: &str) -> Vec<String> {
    let blocks = plain(text);
    blocks
        .iter()
        .flat_map(|b| b.pieces.iter().map(|p| p.text.clone()))
        .collect()
}

/// The text's bytes behind the drawn `words`.
fn behind<'a>(text: &'a str, piece: &Piece, words: &str) -> &'a str {
    let at = piece.text.find(words).expect("drawn");
    let first = piece.own(at).expect("its own");
    let last = piece.own(at + words.len() - 1).expect("its own");
    &text[first.start..last.end]
}

fn styles<'a>(text: &'a str, piece: &'a Piece) -> Vec<(&'a str, &'a Style, &'a str)> {
    let spans = piece.spans.iter();
    spans
        .map(|s| {
            (
                &piece.text[s.drawn.clone()],
                &s.style,
                &text[s.whole.clone()],
            )
        })
        .collect()
}

/// What holds of every piece, whatever the text.
fn sound(text: &str, blocks: &[Block]) {
    let mut before = 0;
    for b in blocks {
        assert!(b.bytes.start >= before, "{b:?} in {text:?}");
        assert!(text.get(b.bytes.clone()).is_some());
        before = b.bytes.end;
        assert!(!b.pieces.is_empty(), "{b:?}");
        for p in &b.pieces {
            piece_is_sound(text, b, p);
        }
    }
}

fn piece_is_sound(text: &str, b: &Block, p: &Piece) {
    let inside = |r: &Range<usize>| b.bytes.start <= r.start && r.end <= b.bytes.end;
    assert!(inside(&p.bytes), "{p:?} in {text:?}");
    let (mut drawn, mut bytes) = (0, 0);
    for s in &p.stretches {
        assert_eq!(s.drawn.start, drawn);
        drawn = s.drawn.end;
        assert!(!s.drawn.is_empty() && s.bytes.start >= bytes && inside(&s.bytes));
        bytes = s.bytes.end;
        if s.is == Is::Letters {
            assert_eq!(p.text[s.drawn.clone()], text[s.bytes.clone()]);
        }
    }
    assert_eq!(drawn, p.text.len());
    for (i, c) in p.text.char_indices() {
        let own = p.own(i).expect("a letter of the text's");
        assert!(text.get(own.clone()).is_some());
        assert!(p.drawn(&own).expect("drawn").contains(&i));
        let end = i + c.len_utf8();
        assert!(inside(&(p.place(end)..p.place(end))));
    }
    for s in &p.spans {
        assert!(p.text.get(s.drawn.clone()).is_some(), "{s:?} in {text:?}");
        assert!(s.whole.start <= s.inside.start && s.inside.end <= s.whole.end);
        assert!(inside(&s.whole));
    }
    for at in p.bytes.start..=p.bytes.end {
        assert!(p.text.is_char_boundary(p.at(at)));
    }
}

#[test]
fn a_letter_leads_back_to_its_own_bytes() {
    let text = "Plain **bold** and *leaning* `code` ~~gone~~ end";
    let p = one(text);
    assert_eq!(p.text, "Plain bold and leaning code gone end");
    for word in ["Plain", "bold", "leaning", "code", "gone", "end"] {
        assert_eq!(behind(text, &p, word), word);
    }
    assert_eq!(
        styles(text, &p),
        [
            ("bold", &Style::Bold, "**bold**"),
            ("leaning", &Style::Em, "*leaning*"),
            ("code", &Style::Code, "`code`"),
            ("gone", &Style::Struck, "~~gone~~"),
        ]
    );
    let bold = &p.spans[0];
    assert_eq!(&text[bold.inside.clone()], "bold");
}

#[test]
fn marks_in_marks_and_marks_left_open() {
    let text = "***both*** and **one *two* three**, 2 * 3 * 4, snake_case_name, **open";
    let p = one(text);
    assert_eq!(
        p.text,
        "both and one two three, 2 * 3 * 4, snake_case_name, **open"
    );
    assert_eq!(
        styles(text, &p),
        [
            ("both", &Style::Em, "***both***"),
            ("both", &Style::Bold, "**both**"),
            ("one two three", &Style::Bold, "**one *two* three**"),
            ("two", &Style::Em, "*two*"),
        ]
    );
}

#[test]
fn an_escapes_letter_owns_its_backslash() {
    let text = r"A \*star\* and \n";
    let p = one(text);
    assert_eq!(p.text, r"A *star* and \n");
    assert_eq!(behind(text, &p, "*star*"), r"\*star\*");
    assert_eq!(p.own(2), Some(2..4));
    // A caret stands before the backslash or after the star, never between.
    assert_eq!((p.place(2), p.place(3)), (2, 4));
}

#[test]
fn a_break_is_one_letter_with_the_next_lines_prefix() {
    let soft = "One\n  two";
    let p = one(soft);
    assert_eq!(p.text, "One two");
    assert_eq!(p.own(3), Some(3..6));

    for hard in ["One  \ntwo", "One\\\ntwo"] {
        let p = one(hard);
        assert_eq!(p.text, "One\ntwo");
        assert_eq!(&hard[p.own(3).unwrap()], &hard[3..hard.len() - 3]);
    }

    let quoted = "> One\n> two";
    let p = one(quoted);
    assert_eq!(p.text, "One two");
    assert_eq!(&quoted[p.own(3).unwrap()], "\n> ");

    let comment = Reading {
        keeps_breaks: true,
        ..Reading::default()
    };
    assert_eq!(read("One\ntwo", &comment)[0].pieces[0].text, "One\ntwo");
}

#[test]
fn spaces_beside_each_other_are_one_but_not_in_code() {
    let text = "One   two `a  b`";
    let p = one(text);
    assert_eq!(p.text, "One two a  b");
    assert_eq!(p.own(3), Some(3..6));
}

#[test]
fn links_of_each_kind() {
    let text = "See [the *map*](maps/a.md \"A map\"), https://a.example/b(c). <https://b.example> <me@c.example>";
    let p = one(text);
    assert_eq!(
        p.text,
        "See the map, https://a.example/b(c). https://b.example me@c.example"
    );
    let links: Vec<_> = styles(text, &p)
        .into_iter()
        .filter_map(|(words, style, _)| match style {
            Style::Link(to) => Some((words, to.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        links,
        [
            ("the map", "maps/a.md"),
            ("https://a.example/b", "https://a.example/b"),
            ("https://b.example", "https://b.example"),
            ("me@c.example", "mailto:me@c.example"),
        ]
    );
    assert_eq!(&text[p.spans[0].inside.clone()], "the *map*");
}

#[test]
fn a_link_of_an_address_is_one_link() {
    let text = "[https://a.example](https://b.example) and [a (b)](c_(d).md)";
    let p = one(text);
    assert_eq!(p.text, "https://a.example and a (b)");
    assert_eq!(p.spans.len(), 2);
    assert_eq!(p.spans[0].style, Style::Link("https://b.example".into()));
    assert_eq!(p.spans[1].style, Style::Link("c_(d).md".into()));
}

#[test]
fn a_page_by_its_title_is_a_unit() {
    let text = "Under [[birch]] now";
    let p = one(text);
    assert_eq!(p.text, "Under The birch now");
    for i in 6..15 {
        assert_eq!(&text[p.own(i).unwrap()], "[[birch]]");
    }
    assert_eq!(p.spans[0].style, Style::Link("birch".into()));
    // A caret goes to its nearer end, and a byte inside it to its start.
    assert_eq!((p.place(7), p.place(14)), (6, 15));
    assert_eq!((p.at(6), p.at(9), p.at(15)), (6, 6, 15));
    assert_eq!(p.drawn(&(8..9)), Some(6..15));
}

#[test]
fn a_page_without_a_title_and_one_with_words_keep_their_letters() {
    let text = "[[trees/oak#bark]] and [[birch|white one]]";
    let p = one(text);
    assert_eq!(p.text, "oak and white one");
    assert_eq!(behind(text, &p, "oak"), "oak");
    assert_eq!(behind(text, &p, "white one"), "white one");
    assert_eq!(p.spans[0].style, Style::Link("trees/oak#bark".into()));
    assert_eq!(p.spans[1].style, Style::Link("birch".into()));
    // Where the page has no names, the brackets are words.
    assert_eq!(words("[[oak]]"), ["[[oak]]"]);
}

#[test]
fn a_picture_is_a_unit_by_its_words_or_its_file() {
    let text = "![A **red** boat](img/boat.png) ![](img/sea.png)";
    let p = one(text);
    assert_eq!(p.text, "A **red** boat sea.png");
    assert_eq!(p.own(3), Some(0..31));
    assert_eq!(p.spans.len(), 2);
    assert_eq!(p.spans[0].style, Style::Picture("img/boat.png".into()));
}

#[test]
fn numbers_are_links_where_asked() {
    let refs = Reading {
        refs: true,
        ..Reading::default()
    };
    let p = &read("Fixes #12, not a#3", &refs)[0].pieces[0];
    assert_eq!(p.spans.len(), 1);
    assert_eq!(p.spans[0].style, Style::Link("#12".into()));
    assert!(one("Fixes #12").spans.is_empty());
}

#[test]
fn a_link_the_page_lays_keeps_the_letters_bytes() {
    let lays = |words: &str| {
        let at = words.find("src/map.rs");
        at.map(|at| (at..at + 10, "file:map".to_string()))
            .into_iter()
            .collect()
    };
    let how = Reading {
        lays: Some(&lays),
        ..Reading::default()
    };
    let text = "In **the** src/map.rs file";
    let p = &read(text, &how)[0].pieces[0];
    assert_eq!(behind(text, p, "src/map.rs"), "src/map.rs");
    assert_eq!(p.spans[1].style, Style::Link("file:map".into()));
    // Not over a link that is there already.
    let p = &read("[src/map.rs](a)", &how)[0].pieces[0];
    assert_eq!(p.spans.len(), 1);
}

#[test]
fn headings_of_both_kinds() {
    let text = "# One #\n\nTwo\nmore\n---\n\n### C#\n#\n#no";
    let blocks = plain(text);
    let kinds: Vec<_> = blocks.iter().map(|b| b.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            Kind::Heading(1),
            Kind::Heading(2),
            Kind::Heading(3),
            Kind::Heading(1),
            Kind::Para
        ]
    );
    assert_eq!(words(text), ["One", "Two more", "C#", "", "#no"]);
    assert_eq!(&text[blocks[1].bytes.clone()], "Two\nmore\n---");
    // An empty heading's words would go after its mark.
    let empty = &blocks[3].pieces[0];
    assert_eq!(empty.bytes.start, blocks[3].bytes.end);
}

#[test]
fn items_know_their_mark_their_box_and_their_depth() {
    let text =
        "- one\n  - two\n    lazy\n- [x] done\n- [ ] to do\n\n  more\n1. first\n2) second\n-";
    let blocks = plain(text);
    let seen: Vec<_> = blocks
        .iter()
        .map(|b| match &b.kind {
            Kind::Item(i) => (
                &text[i.marker.clone()],
                i.checked,
                b.depth,
                b.pieces[0].text.as_str(),
            ),
            _ => ("", None, b.depth, b.pieces[0].text.as_str()),
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("-", None, 0, "one"),
            ("-", None, 1, "two lazy"),
            ("-", Some(true), 0, "done"),
            ("-", Some(false), 0, "to do"),
            ("", None, 1, "more"),
            ("1.", None, 0, "first"),
            ("2)", None, 0, "second"),
            ("-", None, 0, ""),
        ]
    );
}

#[test]
fn what_is_empty_has_its_place() {
    // An item, a task, a cell, a quote, code: each where a letter would go.
    for (text, at) in [
        ("- ", 2),
        ("-", 1),
        ("- [ ] ", 6),
        ("> ", 2),
        ("```\n```", 3),
        ("## ", 3),
    ] {
        let p = one(text);
        assert_eq!((p.text.as_str(), p.bytes.clone()), ("", at..at), "{text:?}");
        assert_eq!((p.place(0), p.at(at), p.span()), (at, 0, None));
        assert_eq!(p.own(0), None);
        assert_eq!(p.drawn(&(0..text.len())), None);
    }
    let table = "| a |  |\n|---|---|\n|| b |";
    let blocks = plain(table);
    assert_eq!(blocks[0].kind, Kind::Table(vec![2, 2]));
    let places: Vec<_> = blocks[0].pieces.iter().map(|p| p.bytes.clone()).collect();
    assert_eq!(places, [2..3, 6..6, 20..20, 22..23]);
}

#[test]
fn a_quote_holds_blocks_of_its_own() {
    let text = "> One\n>\n> - two\n>> deep\n\nOut";
    let blocks = plain(text);
    let seen: Vec<_> = blocks
        .iter()
        .map(|b| (b.quotes, b.pieces[0].text.as_str()))
        .collect();
    assert_eq!(seen, [(1, "One"), (1, "two"), (2, "deep"), (0, "Out")]);
}

#[test]
fn code_keeps_its_lines_and_names_its_language() {
    let text = "```rust\nfn a() {\n\n\tb **c**\n}\n```\nafter";
    let blocks = plain(text);
    assert_eq!(blocks[0].kind, Kind::Code(Some("rust".into())));
    let p = &blocks[0].pieces[0];
    assert_eq!(p.text, "fn a() {\n\n    b **c**\n}");
    assert_eq!(&text[p.own(11).unwrap()], "\t");
    assert_eq!(words(text)[1], "after");

    // In an item its lines stand as far in as the fence, and a fence
    // nobody closed runs to the end.
    let text = "- one\n  ~~~\n  a\n    b";
    let blocks = plain(text);
    assert_eq!(blocks[1].depth, 1);
    assert_eq!(blocks[1].pieces[0].text, "a\n  b");
}

#[test]
fn code_in_a_line() {
    assert_eq!(one("`` a`b `` and `*c*`").text, "a`b and *c*");
    assert_eq!(one("a ` b").text, "a ` b");
    assert_eq!(one("`one\ntwo`").text, "one two");
}

#[test]
fn a_tables_cells() {
    let text = "| **a** | b \\| c |\n|:--|--:|\n| `d \\| e` | [[birch\\|f]] |\n| [[birch|g]] | - |";
    let blocks = wiki(text);
    assert_eq!(blocks[0].kind, Kind::Table(vec![2, 2, 2]));
    let cells: Vec<_> = blocks[0].pieces.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(cells, ["a", "b | c", "d | e", "f", "g", "-"]);
}

#[test]
fn rules_and_what_is_hidden() {
    let text = "---\ntitle: A\n---\nOne\n\n***\nTwo";
    let blocks = plain(text);
    assert_eq!(blocks[0].kind, Kind::Front);
    assert_eq!(blocks[0].pieces[0].text, "title: A");
    assert_eq!(blocks[2].kind, Kind::Rule);
    assert_eq!(&text[blocks[2].pieces[0].bytes.clone()], "***");

    let how = Reading {
        hidden: vec![0..16],
        ..Reading::default()
    };
    let blocks = read(text, &how);
    assert_eq!(blocks.len(), 3);
    assert_eq!(&text[blocks[0].bytes.clone()], "One");
}

#[test]
fn words_are_written_in_after_a_letter() {
    let text = "Keep **this** now";
    let mut p = one(text);
    assert!(p.write_in(10, " new", 0));
    assert!(p.write_in(10, " too", 1));
    assert!(p.write_in(2, "!", 2));
    assert!(!p.write_in(5, "?", 3));
    assert_eq!(p.text, "Kee!p this new too now");
    assert_eq!(&p.text[p.spans[0].drawn.clone()], "this");
    assert_eq!(p.own(3), None);
    assert_eq!(behind(text, &p, "now"), "now");
    assert_eq!(p.own(12), None);
    // A caret in them stands after the letter before them.
    assert_eq!(p.place(4), 3);
    assert_eq!(p.place(13), 11);
    let drawn: usize = p.stretches.iter().map(|s| s.drawn.len()).sum();
    assert_eq!(drawn, p.text.len());
}

/// Texts of every sort of mark, cut short at every letter and with lines
/// of theirs lost, hold what is said of a piece.
#[test]
fn whatever_the_text_every_letter_has_its_bytes() {
    let page = "---\na: b\n---\n# Tïtle [[birch]]\n\nA **b *c* d** \\* `e` \
        [f](g) ![h](i)  \nj\\\nk <https://l.example>\n\n> - [ ] m\n>   n\n>\n> ```x\n> o\n> ```\n\
        \n| p | |\n|---|---|\n| `q\\|r` | [[birch|s]] |\n\n1. t\n   - u\n\n     v\n***\nw\n===\r\nx ~~y~~ _z_\n";
    for (end, _) in page.char_indices() {
        sound(&page[..end], &wiki(&page[..end]));
        sound(&page[end..], &wiki(&page[end..]));
    }
    let lines: Vec<&str> = page.split_inclusive('\n').collect();
    for a in 0..lines.len() {
        for b in a..lines.len() {
            let text = lines[..a].concat() + &lines[b..].concat();
            sound(&text, &wiki(&text));
        }
    }
}

/// Marks nobody closes cost no more on a long paragraph than on short
/// ones: ten times the text takes nowhere near a hundred times as long.
#[test]
fn a_long_paragraph_of_open_marks_is_read_in_step_with_its_length() {
    for bit in [
        "*a ",
        "**a _b",
        "[a",
        "![a",
        "[a](",
        "`a ``b ",
        "<a:",
        "[[a",
        "~~a",
        "a* ",
        "(](",
        "http://[",
        "[a](b) ![",
        "*a_ ",
    ] {
        let text = bit.repeat(200_000 / bit.len());
        let from = Instant::now();
        sound_ends(&wiki(&text));
        let took = from.elapsed();
        assert!(took.as_secs() < 5, "{bit:?} took {took:?}");
    }
    let quotes = ">".repeat(200_000);
    sound_ends(&wiki(&quotes));
}

fn sound_ends(blocks: &[Block]) {
    assert_eq!(blocks.len(), 1);
}

/// What is copied of `text` when the page's words from `from` to the end
/// of `to` are chosen.
fn copy_of(text: &str, from: &str, to: &str) -> String {
    let blocks = wiki(text);
    let mut pieces = blocks.iter().flat_map(|b| &b.pieces);
    let place = |words: &str, p: &Piece| Some((p.text.find(words)?, p.clone()));
    let (at, p) = pieces.clone().find_map(|p| place(from, p)).expect("drawn");
    let start = p.own(at).expect("own").start;
    let (at, p) = pieces.find_map(|p| place(to, p)).expect("drawn");
    let end = p.own(at + to.len() - 1).expect("own").end;
    copied(text, &blocks, &(start..end)).expect("something chosen")
}

#[test]
fn a_copy_is_the_markdown_of_the_words() {
    let text = "One **two *three* four** and [the map](a.md) by [[birch]] or [[trees/oak]] \\*";
    for (from, to, copy) in [
        ("One", "One", "One"),
        ("two", "four", "**two *three* four**"),
        ("three", "three", "***three***"),
        ("two", "two", "**two**"),
        ("ree", "fo", "***ree* fo**"),
        ("One", "two", "One **two**"),
        ("map", "map", "[map](a.md)"),
        ("birch", "birch", "[[birch]]"),
        ("oa", "oa", "[[trees/oak]]"),
        ("*", "*", "\\*"),
    ] {
        assert_eq!(copy_of(text, from, to), copy, "{from} to {to}");
    }
}

#[test]
fn a_copy_across_blocks_keeps_what_stands_before_their_words() {
    let text = "# One\n\n- [ ] two **three**\n- four five\n\n> six\n\n```sh\na\nb\n```\n\n| c | d |\n|---|---|\n| e | gh |\n\nend";
    for (from, to, copy) in [
        ("One", "three", "# One\n\n- [ ] two **three**"),
        ("three", "four", "**three**\n- four"),
        ("two", "five", "- [ ] two **three**\n- four five"),
        ("five", "six", "five\n\n> six"),
        ("six", "a", "> six\n\n```sh\na\n```"),
        ("b", "d", "```sh\nb\n```\n\n| c | d |"),
        ("gh", "end", "| e | gh |\n\nend"),
    ] {
        assert_eq!(copy_of(text, from, to), copy, "{from} to {to}");
    }
}
