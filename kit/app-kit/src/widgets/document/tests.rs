use super::*;
use std::ops::Range;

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
        let mut at = b.bytes.start;
        for p in &b.pieces {
            assert!(p.bytes.start >= at, "{b:?} in {text:?}");
            at = p.bytes.end;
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
    let (from, to) = (p.place(0), p.place(p.text.len()));
    assert!(inside(&(from..to)), "{p:?} in {text:?}");
    assert!(text.is_char_boundary(from) && text.is_char_boundary(to));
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
    let (bare, folder) = (one("![](/)"), one("![ ](img/)"));
    assert_eq!((bare.text.as_str(), folder.text.as_str()), ("/", "img"));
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

/// A number wrapped to a line's start is a word of its paragraph; the next
/// item of a list is an item whatever its number.
#[test]
fn a_paragraph_is_broken_by_a_list_that_starts_at_1() {
    let kinds = |text: &str| -> Vec<&str> {
        let kind = |b: &Block| match b.kind {
            Kind::Item(_) => "item",
            _ => "para",
        };
        plain(text).iter().map(kind).collect()
    };
    assert_eq!(kinds("It was\n1986. A good year"), ["para"]);
    assert_eq!(
        words("It was\n1986. A good year"),
        ["It was 1986. A good year"]
    );
    assert_eq!(kinds("Do\n1. this\n2. that"), ["para", "item", "item"]);
    assert_eq!(kinds("> It was\n> 2) of them"), ["para"]);
    assert_eq!(kinds("- It was\n  1986. A good year"), ["item"]);
    assert_eq!(
        kinds("- a\n\n  It was\n  1986. A good year"),
        ["item", "para"]
    );
    assert_eq!(kinds("- a\n\n  b\n2. c"), ["item", "para", "item"]);
    assert_eq!(kinds("4. a\n5. b\n   - c\n6. d"), ["item"; 4]);
    assert_eq!(kinds("Then\n\n7. a"), ["para", "item"]);
    assert_eq!(kinds("<!-- so -->\n5. a"), ["para", "item"]);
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

/// What a text shows while the caret stands at its `|`.
fn at_caret(text: &str) -> Vec<(Kind, usize, usize, String)> {
    let at = text.find('|').expect("a caret");
    let text = text.replacen('|', "", 1);
    let how = Reading {
        caret: Some(at),
        ..Reading::default()
    };
    let blocks = read(&text, &how);
    sound(&text, &blocks);
    let shown = |b: &Block| (b.kind.clone(), b.quotes, b.depth, b.pieces[0].text.clone());
    blocks.iter().map(shown).collect()
}

#[test]
fn a_blank_line_is_drawn_while_the_caret_stands_on_it() {
    let empty = |quotes, depth| (Kind::Para, quotes, depth, String::new());
    assert_eq!(at_caret("|"), [empty(0, 0)]);
    assert_eq!(at_caret("One\n\n|\n\nTwo")[1], empty(0, 0));
    assert_eq!(at_caret("One\n\n|\n\nTwo").len(), 3);
    assert_eq!(at_caret("> One\n>\n> |")[1], empty(1, 0));
    assert_eq!(at_caret("- One\n\n  |")[1], empty(0, 1));
    assert_eq!(at_caret("- One\n\n|")[1], empty(0, 0));
    assert_eq!(at_caret("One|\n\n\n\nTwo").len(), 2);
    // The line a break the writer asked for leads to.
    assert_eq!(at_caret("One  \n|")[0].3, "One\n");
    assert_eq!(at_caret("> One  \n> |")[0].3, "One\n");
    assert_eq!(at_caret("One\n|").len(), 2);
}

#[test]
fn every_space_is_drawn_in_the_carets_words() {
    let shown = |text: &str| at_caret(text).remove(0).3;
    assert_eq!(shown("One   two |"), "One   two ");
    assert_eq!(shown("# One  |"), "One  ");
    assert_eq!(shown("# One | #"), "One ");
    assert_eq!(shown("# C#  |"), "C#  ");
    assert_eq!(shown("a \nb|"), "a  b");
    assert_eq!(shown("a  \nb|"), "a\nb");
    assert_eq!(shown("a   b\n\n|c"), "a b");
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

#[test]
fn a_line_like_a_table_has_a_place_in_it() {
    for text in [
        "|---|",
        "|\\|",
        "|---|\n|---|",
        "||",
        "|\u{a0}|",
        "|---|\u{2003}|",
        "| a |\n|\\|",
        "> |-|",
    ] {
        sound(text, &wiki(text));
    }
    // Dashes with no row beside them are words, as is a bar let through.
    assert_eq!(plain("|---|")[0].kind, Kind::Para);
    assert_eq!(words("|---|"), ["|---|"]);
    assert_eq!(words("|\\|"), ["||"]);
    // A cell of a space of another kind has its place before it.
    assert_eq!(one("|\u{a0}|").bytes, 1..1);
}

#[test]
fn a_hidden_line_in_code_is_nobodys() {
    let text = "> ```\n> a\n> b hidden\n> c\n> ```";
    let at = text.find("b hidden").unwrap();
    let how = Reading {
        hidden: vec![at..at + 3],
        ..Reading::default()
    };
    let blocks = read(text, &how);
    sound(text, &blocks);
    for s in blocks
        .iter()
        .flat_map(|b| &b.pieces)
        .flat_map(|p| &p.stretches)
    {
        assert!(!text[s.bytes.clone()].contains("hidden"), "{s:?}");
    }
    let text = "```\na\nhidden\n  c\n```";
    let how = Reading {
        hidden: vec![6..12],
        ..Reading::default()
    };
    let p = &read(text, &how)[0].pieces[0];
    assert_eq!(p.text, "a\n  c");
    // The break is the one before the line it leads to.
    assert_eq!(p.own(1), Some(12..13));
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

/// Made-up texts of marks beside each other as nobody would write them:
/// the same ones each time.
#[test]
fn whatever_the_marks_every_letter_has_its_bytes() {
    let bits = [
        "|",
        "|---|",
        "\\",
        "\n",
        "\n",
        "\r\n",
        "\n\n",
        " ",
        "  ",
        "\t",
        "\u{a0}",
        "\u{2003}",
        "a",
        "ï",
        "水",
        "*",
        "**",
        "_",
        "~~",
        "`",
        "``",
        "```",
        "~~~",
        "[",
        "![",
        "]",
        "](",
        "](/)",
        ")",
        "(b)",
        "[[",
        "]]",
        "[[birch]]",
        "<",
        ">",
        "> ",
        "https://a.example",
        "#",
        "# ",
        "- ",
        "- [ ] ",
        "1. ",
        "- ```\n",
        "---",
        "===",
    ];
    let lays = |words: &str| {
        let ends = words.char_indices().map(|(at, c)| (at, at + c.len_utf8()));
        let every = ends.step_by(3);
        every.map(|(a, z)| (a..z, "laid".to_string())).collect()
    };
    let names = |slug: &str| (slug == "birch").then(|| "The birch".to_string());
    let mut seed = 7u64;
    let mut any = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    for _ in 0..6000 {
        let text: String = (0..1 + any(14)).map(|_| bits[any(bits.len())]).collect();
        let (a, b) = (any(text.len() + 1), any(text.len() + 1));
        let hidden = a.min(b)..a.max(b);
        sound(&text, &wiki(&text));
        let how = Reading {
            hidden: vec![hidden.clone()],
            names: Some(&names),
            lays: Some(&lays),
            ..Reading::default()
        };
        let caret = Reading {
            caret: Some(text.floor_char_boundary(a)),
            names: Some(&names),
            keeps_breaks: b % 2 == 0,
            ..Reading::default()
        };
        sound(&text, &read(&text, &caret));
        let blocks = read(&text, &how);
        sound(&text, &blocks);
        for s in blocks
            .iter()
            .flat_map(|b| &b.pieces)
            .flat_map(|p| &p.stretches)
        {
            // The break before a line in view may be a hidden line's.
            let apart = s.bytes.end <= hidden.start
                || hidden.end <= s.bytes.start
                || text[s.bytes.clone()].starts_with('\n');
            assert!(
                hidden.is_empty() || apart,
                "{s:?} is of {hidden:?} in {text:?}"
            );
        }
    }
}

/// What reading costs, by the clock of one thread, which Windows has not.
#[cfg(unix)]
mod cost {
    use super::*;
    use rustix::time::{ClockId, clock_gettime};

    /// How many times as long a text eight times as long takes to read. The time
    /// is this thread's own on the processor, as others use the machine too, and
    /// the least of a few tries.
    fn grows(text: impl Fn(usize) -> String, how: &Reading) -> f64 {
        let (short, long) = (text(25_000), text(200_000));
        let spent = || {
            let t = clock_gettime(ClockId::ThreadCPUTime);
            t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
        };
        let took = |text: &str| {
            let from = spent();
            assert!(!read(text, how).is_empty());
            spent() - from
        };
        let (mut a, mut b) = (f64::MAX, f64::MAX);
        for _ in 0..5 {
            (a, b) = (a.min(took(&short)), b.min(took(&long)));
            if b / a < STEPS {
                break;
            }
        }
        b / a
    }

    /// In step with its length it would be 8, some more for the memory it
    /// takes, and 64 if each letter cost all the others.
    const STEPS: f64 = 32.;

    #[test]
    fn a_long_paragraph_is_read_in_step_with_its_length() {
        let names = |_: &str| None;
        let how = Reading {
            names: Some(&names),
            ..Reading::default()
        };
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
            ">",
            "- ```\na\n- ~~~\nb\n",
        ] {
            let grew = grows(|long| bit.repeat(long / bit.len()), &how);
            assert!(grew < STEPS, "{bit:?} took {grew} times as long");
        }
        for (open, close) in [
            ("![", "](a)"),
            ("[", "](a)"),
            ("*", "*"),
            ("[![", "](a)](b)"),
        ] {
            let nested = |long: usize| {
                let n = long / (open.len() + close.len());
                open.repeat(n) + "a" + &close.repeat(n)
            };
            let grew = grows(nested, &how);
            assert!(grew < STEPS, "{open:?} nested took {grew} times as long");
        }
        // Code in as many items as its line has marks.
        let grew = grows(|long| "- ".repeat(long / 2) + "```", &how);
        assert!(grew < STEPS, "a line of marks took {grew} times as long");
    }

    #[test]
    fn links_the_page_lays_cost_in_step_with_their_number() {
        let lays = |words: &str| {
            let every = words.match_indices("ab");
            every
                .map(|(at, _)| (at..at + 2, "laid".to_string()))
                .collect()
        };
        let how = Reading {
            lays: Some(&lays),
            ..Reading::default()
        };
        for bit in ["ab ", "`ab` ab "] {
            let grew = grows(|long| bit.repeat(long / bit.len()), &how);
            assert!(grew < STEPS, "{bit:?} took {grew} times as long");
        }
    }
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

#[test]
fn a_copy_of_quoted_code_is_code_again() {
    let text = "> one\n> two\n>\n> ```sh\n> a\n>   b\n> c\n> ```\n>\n> end\n\n- item\n  ~~~\n  hh\n  ff\n  ~~~\n\nlast";
    for (from, to, copy) in [
        // Within one text its words, without what stands before its lines.
        ("a", "c", "a\n  b\nc"),
        ("one", "two", "one\ntwo"),
        ("hh", "ff", "hh\nff"),
        ("  b", "end", "> ```sh\n>   b\n> c\n> ```\n>\n> end"),
        ("c", "end", "> ```sh\n> c\n> ```\n>\n> end"),
        ("two", "a", "> two\n>\n> ```sh\n> a\n> ```"),
        ("ff", "last", "  ~~~\n  ff\n  ~~~\n\nlast"),
        ("item", "hh", "- item\n  ~~~\n  hh\n  ~~~"),
    ] {
        assert_eq!(copy_of(text, from, to), copy, "{from} to {to}");
    }

    // Without the item's mark, which the words chosen are after.
    let text = "> - ```sh\n>   aa\n>   bb\n>   ```\n>\n> end";
    for (from, copy) in [
        ("aa", ">   ```sh\n>   aa\n>   bb\n>   ```\n>\n> end"),
        ("bb", ">   ```sh\n>   bb\n>   ```\n>\n> end"),
    ] {
        assert_eq!(copy_of(text, from, "end"), copy, "{from} to end");
    }
}

/// Pages with code in lists and quotes, and how many links to `knots` each
/// has outside its code. A link to `x` is always code. The brain counts links
/// by the same rule (`engine/brain/src/links.rs`, whose test has most of these
/// pages), but where nobody closed a fence: its words are code here, to the
/// end of what they are in, and text there, so that no link is lost for a
/// mark left out. ahjo-l6gx has the other shapes in which they differ.
pub(in crate::widgets) const CODES: &[(&str, usize)] = &[
    ("- ```\n  [[x]]\n  ```\n\n[[knots]]\n", 1),
    ("- ```\n  [[x]]\n  ```\n[[knots]]\n```\n[[x]]\n```\n", 1),
    ("- a\n  ```\n  [[x]]\n  ```\n  [[knots]]\n", 1),
    ("1. - ~~~\n     [[x]]\n     ~~~\n\n[[knots]]\n", 1),
    ("> 1. ~~~\n>    [[x]]\n>    ~~~\n>\n> [[knots]]\n", 1),
    ("- ```\n  [[x]]\n```\n[[knots]]\n", 1),
    // Never closed in its quote or item.
    ("> ```\n> a\n\n[[knots]]\n\n```\nb\n```\n", 1),
    ("- ```\n  a\n- b\n\n[[knots]]\n\n```\nb\n```\n", 1),
    ("- a\n  ```\n  b\n\n[[knots]]\n\n```\nb\n```\n", 1),
    ("> ```\n\n[[knots]]\n\n> ```\n> [[x]]\n> ```\n", 1),
    // Its lines may stand less far in than its item, as a script's do.
    (
        "1. Run:\n   ```sh\n   cat <<EOF\n[[x]]\nEOF\n   ```\n2. Then [[knots]]\n",
        1,
    ),
    ("- ```\n[[x]]\n  ```\n- [[knots]]\n", 1),
    ("> 1. ```\n> [[x]]\n>   ```\n> 2. [[knots]]\n", 1),
    // The next fence is another block's.
    ("- ```\n  a\n- [[knots]]\n- ```\n  [[x]]\n  ```\n", 1),
    (
        "- ```\n  a\n\n[[knots]]\n> ```\n> [[x]]\n> ```\n- b\n  ```\n  [[x]]\n  ```\n",
        1,
    ),
    // Closed at the margin.
    ("  ```sh\n  [[x]]\n```\n[[knots]]\n\n```\n[[x]]\n```\n", 1),
    // None of these closes a block.
    ("```md\n  ```sh\n[[x]]\n```\n[[knots]]\n", 1),
    ("```md\n- ```\n[[x]]\n```\n[[knots]]\n", 1),
    ("````md\n```\n[[x]]\n```\n````\n[[knots]]\n", 1),
    ("```md\n~~~\n[[x]]\n```\n[[knots]]\n", 1),
    ("```x``` [[knots]]\n[[knots]]\n```\n[[x]]\n```\n", 2),
    (">```\n>[[x]]\n>  ```\n\n[[knots]]\n", 1),
    // After a task's box a fence is the task's words.
    ("- [ ] ``` [[knots]]\n", 1),
];

#[test]
fn a_block_of_code_ends_with_its_own_fence_or_with_what_it_is_in() {
    for &(text, links) in CODES {
        let blocks = wiki(text);
        sound(text, &blocks);
        let spans = blocks.iter().flat_map(|b| &b.pieces).flat_map(|p| &p.spans);
        let found: Vec<_> = spans
            .filter_map(|s| match &s.style {
                Style::Link(to) => Some(to.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(found, vec!["knots"; links], "{text:?}");
    }
}

#[test]
fn code_after_a_lists_mark_is_in_its_item() {
    let text = "> 2. - ```sh\n>        a\n>      b\n>\n>      ```\n>\n> after";
    let blocks = plain(text);
    let kinds: Vec<_> = (blocks.iter())
        .map(|b| match &b.kind {
            Kind::Item(item) => (b.depth, item.number.as_deref().unwrap_or("-")),
            Kind::Code(lang) => (b.depth, lang.as_deref().unwrap_or("")),
            _ => (b.depth, "words"),
        })
        .collect();
    assert_eq!(kinds, [(0, "2."), (1, "-"), (2, "sh"), (0, "words")]);
    assert_eq!(blocks[2].pieces[0].text, "  a\nb\n");
    sound(text, &blocks);

    // The space after code nobody closed is not the code's.
    let text = "- ```\n  a\n\n\nafter";
    let blocks = plain(text);
    assert_eq!(&text[blocks[1].bytes.clone()], "```\n  a");
}

#[test]
fn a_copy_leaves_out_what_code_hides_and_takes_a_rule() {
    let text = "a\n\n```\nb\nhide\nc\n```\n\n---\n\nz";
    let hide = text.find("hide").expect("a line");
    let how = Reading {
        hidden: vec![hide..hide + 4],
        ..Reading::default()
    };
    let blocks = read(text, &how);
    let copy = |from: &str, to: &str| {
        let bytes = text.find(from).unwrap()..text.find(to).unwrap() + to.len();
        copied(text, &blocks, &bytes)
    };
    assert_eq!(copy("b", "c").as_deref(), Some("b\nc"));
    let all = text.replace("hide\n", "");
    assert_eq!(copy("a", "z").as_deref(), Some(&*all));
    assert_eq!(copy("---", "---").as_deref(), Some("---"));
}
