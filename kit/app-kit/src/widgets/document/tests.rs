use super::*;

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
