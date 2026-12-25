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
    let last = head.rsplit('\n').next().unwrap_or(head);
    let gap = if fence(last).is_some() { "\n" } else { "" };
    match open_block(head) {
        Some(block) => format!("{head}{gap}…\n{}", block.close),
        None => format!("{head}{gap}…"),
    }
}

/// A code block that a text ends inside of.
#[derive(Debug, PartialEq, Eq)]
pub struct OpenBlock {
    /// Where its first line starts, in bytes.
    pub start: usize,
    /// The line that closes it.
    pub close: String,
}

/// The fenced code block that `text`, Markdown, leaves open.
pub fn open_block(text: &str) -> Option<OpenBlock> {
    let mut open: Option<(OpenBlock, Fence)> = None;
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let found = fence(line);
        open = match open {
            None => found.map(|fence| {
                let close = format!("{}{}", fence.before, fence.marks);
                (OpenBlock { start, close }, fence)
            }),
            // A quoted block ends with its quote.
            Some((_, by)) if by.before.contains('>') && !line.trim_start().starts_with('>') => None,
            Some((_, by)) if found.as_ref().is_some_and(|fence| fence.closes(&by)) => None,
            open => open,
        };
        start += line.len();
    }
    open.map(|(block, _)| block)
}

/// A line of three or more backticks or tildes, which opens a code block or
/// closes one.
struct Fence<'a> {
    /// What stands before the marks: spaces and the marks of a quote.
    before: &'a str,
    marks: &'a str,
    /// Whether words follow, as the language does where a block opens.
    has_words: bool,
}

impl Fence<'_> {
    fn closes(&self, open: &Fence) -> bool {
        !self.has_words && self.marks.starts_with(open.marks)
    }
}

fn fence(line: &str) -> Option<Fence<'_>> {
    let line = line.trim_end();
    let marked = line.trim_start_matches([' ', '\t', '>']);
    let mark = marked.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let words = marked.trim_start_matches(mark);
    let (before, _) = line.split_at(line.len() - marked.len());
    let (marks, _) = marked.split_at(marked.len() - words.len());
    // Backticks with another after them are code in a line of text.
    let is_fence = marks.len() >= 3 && !(mark == '`' && words.contains('`'));
    is_fence.then_some(Fence {
        before,
        marks,
        has_words: !words.trim().is_empty(),
    })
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
        for most in 0..text.len() {
            let cut = cut_markdown(text, most);
            assert_eq!(open_block(&cut), None, "{most}: {cut}");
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
