//! Answers a chat gets short. A chat pays for every byte of an answer before
//! it can read any of it, so a command whose answer is long gives a chat a
//! summary and everybody else all of it (ahjo-k1dq.14). The commands that do
//! so take the same arguments: `full` for all of it, `limit` for how many of
//! a list, `cursor` for the next ones where there is one list. A summary's
//! `shortened` says what it left out and which of them gives it.

use serde::Serialize;

use super::{chat, through_connectors};

/// Whether to answer with a summary: as `full` says, and when the caller did
/// not say, whether a chat asks. The app, the command line and the node's own
/// areas get all of it, as they did before there were summaries.
pub fn summary(full: Option<bool>) -> bool {
    match full {
        Some(full) => !full,
        None => through_connectors() || chat().is_some(),
    }
}

/// `text` cut to `most` characters, with an … where it was cut.
pub fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_owned(),
    }
}

/// `text`, Markdown of many lines, cut to `most` characters as [`cut`] does,
/// with a code block that the cut leaves open closed after it, so that what
/// follows does not read as code. The `…` is then on a line of its own, as it
/// is after a line that opens or closes a block.
pub fn cut_markdown(text: &str, most: usize) -> String {
    let Some((at, _)) = text.char_indices().nth(most) else {
        return text.to_owned();
    };
    let head = text[..at].trim_end();
    let last_line = head.rfind('\n').map_or(0, |at| at + 1);
    match last_block(head) {
        Some((block, true)) => {
            // Within the list or quote that the block is in, as its close is.
            // A line with nothing but a quote's mark is short of the list's.
            let has_code = block.start < last_line
                && !head[last_line..]
                    .trim_start_matches([' ', '\t', '>'])
                    .is_empty();
            let gap = match has_code {
                true => String::new(),
                false => format!("\n{}", block.within),
            };
            format!("{head}{gap}…\n{}", block.close)
        }
        Some((_, false)) => format!("{head}\n…"),
        None => format!("{head}…"),
    }
}

/// A code block that a text ends with.
#[derive(Debug, PartialEq, Eq)]
pub struct OpenBlock {
    /// Where its first line starts, in bytes.
    pub start: usize,
    /// The line that closes it.
    pub close: String,
    /// What a line within it starts with, for the lists and quotes it is in.
    within: String,
}

/// The fenced code block that `text`, Markdown, leaves open.
pub fn open_block(text: &str) -> Option<OpenBlock> {
    last_block(text).and_then(|(block, is_open)| is_open.then_some(block))
}

/// The fenced code block that `text` ends with, and whether it is open still.
fn last_block(text: &str) -> Option<(OpenBlock, bool)> {
    use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
    // The last fenced block, and where the code in it ends.
    let (mut last, mut code_end, mut is_in) = (None, 0, false);
    for (event, at) in Parser::new_ext(text, Options::empty()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_))) => {
                code_end = at.start;
                last = Some(at);
                is_in = true;
            }
            Event::Text(_) if is_in => code_end = at.end,
            Event::End(TagEnd::CodeBlock) => is_in = false,
            _ => {}
        }
    }
    let at = last?;
    let start = text[..at.start].rfind('\n').map_or(0, |line| line + 1);
    let before = &text[start..at.start];
    // A quote ends with its first line that is not marked as one.
    let after = &text[at.end..];
    let after = after.strip_prefix('\n').unwrap_or(after);
    if !after.trim().is_empty() || (before.contains('>') && !after.is_empty()) {
        return None;
    }
    let mark = text[at.start..].chars().next()?;
    let fence = &text[at.start..];
    let marks = &fence[..fence.len() - fence.trim_start_matches(mark).len()];
    // The line that closes it is in the block and not in its code.
    let is_closed = text[at.start..at.end]
        .trim_end()
        .rfind('\n')
        .is_some_and(|line| {
            let line = at.start + line + 1;
            let told = text[line..at.end].trim_start_matches([' ', '\t', '>']);
            code_end <= line && told.starts_with(marks)
        });
    // A list's own mark is on its first line alone.
    let within: String = (before.chars())
        .map(|c| if matches!(c, '>' | '\t') { c } else { ' ' })
        .collect();
    let close = format!("{within}{marks}");
    Some((
        OpenBlock {
            start,
            close,
            within,
        },
        !is_closed,
    ))
}

/// The bytes `value` takes in an answer.
pub fn size(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |json| json.len())
}

/// Keeps the first of `items` that take at most `most` bytes in an answer
/// together, one at least, and says whether any went.
pub fn fit<T: Serialize>(items: &mut Vec<T>, most: usize) -> bool {
    let mut taken = 0;
    let fits = items.iter().take_while(|item| {
        // Its comma too.
        taken += size(item) + 1;
        taken <= most
    });
    let fits = fits.count().max(1);
    let is_cut = items.len() > fits;
    items.truncate(fits);
    is_cut
}

/// What a summary's `shortened` says, of the parts that were left out; none
/// when nothing was.
pub fn shortened(left_out: impl IntoIterator<Item = String>) -> Option<String> {
    let left_out: Vec<String> = left_out.into_iter().collect();
    (!left_out.is_empty()).then(|| left_out.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_a_chat_gets_a_summary_unasked() {
        assert!(!summary(None));
        assert!(summary(Some(false)));
        let chat = async { (summary(None), summary(Some(true))) };
        let named = super::super::CHAT.scope(Some("Muse".into()), chat).await;
        assert_eq!(named, (true, false));
        let door = super::super::CONNECTOR.scope(true, async { summary(None) });
        assert!(door.await);
    }

    #[test]
    fn a_text_is_cut_between_characters() {
        assert_eq!(cut("äänikirja", 4), "ääni…");
        assert_eq!(cut("ääni", 4), "ääni");
    }

    #[test]
    fn a_cut_leaves_no_code_block_open() {
        let text = "Run:\n\n```sh\nls -l\n```\n\nThen go on.";
        for (most, cut) in [
            (4, "Run:…"),
            (11, "Run:\n\n```sh\n…\n```"),
            (14, "Run:\n\n```sh\nls…\n```"),
            // In the marks that close it, and after them.
            (20, "Run:\n\n```sh\nls -l\n``…\n```"),
            (21, "Run:\n\n```sh\nls -l\n```\n…"),
            (27, "Run:\n\n```sh\nls -l\n```\n\nThen…"),
        ] {
            assert_eq!(cut_markdown(text, most), cut, "{most}");
        }
        let list = "1. ```sh\n   ls -l\n   ```\n2. Then\n\n> - ~~~\n>   ls\n>   ~~~\n\nThen go on.";
        assert_eq!(cut_markdown(list, 8), "1. ```sh\n   …\n   ```");
        for text in [text, list] {
            for most in 0..text.len() {
                let cut = cut_markdown(text, most);
                assert_eq!(open_block(&cut), None, "{most}: {cut}");
                // What follows is no code.
                let more = format!("{cut}\n\n```\n");
                assert!(open_block(&more).is_some(), "{most}: {cut}");
            }
        }
    }

    #[test]
    fn a_block_is_open_until_marks_like_its_own_close_it() {
        for (text, close) in [
            ("```` md\n```\ncode\n```\n", Some("````")),
            ("~~~\n```\n", Some("~~~")),
            ("```\n```sh\n", Some("```")),
            ("- one\n  ```\n  code", Some("  ```")),
            ("> ```\n> code", Some("> ```")),
            ("> ```\n> code\n\nNo quote.", None),
            ("```\ncode\n`````\n", None),
            ("```code``` in a line", None),
            // On the line of a list, whose mark is not said again.
            ("- ```sh\n  ls\n", Some("  ```")),
            ("- ```sh\n  ls\n  ```\n", None),
            ("1. ```sh\n   ls\n   ```\n\nThen.", None),
            ("1. one\n2. ```sh\n   ls", Some("   ```")),
            ("> - ```sh\n>   ls", Some(">   ```")),
            ("- ```sh\n  ls\n\nNo list.", None),
            // Four spaces in, it is code of another kind, or text.
            ("One:\n\n    ```\n    ls\n", None),
            ("One\n    ```\n", None),
            ("```\ncode\n    ```\n", Some("```")),
        ] {
            let open = open_block(text).map(|block| block.close);
            assert_eq!(open.as_deref(), close, "{text}");
        }
        assert_eq!(open_block("å\n```\ncode").map(|block| block.start), Some(3));
    }

    #[test]
    fn a_list_fits_its_bytes_and_keeps_one() {
        let mut items = vec!["one", "two", "three"];
        assert!(!fit(&mut items, 20));
        assert!(fit(&mut items, 19));
        assert_eq!(items, ["one", "two"]);
        assert!(fit(&mut items, 1));
        assert_eq!(items, ["one"]);
    }
}
