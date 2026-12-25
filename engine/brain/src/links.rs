//! What a page links to: `[[slug]]`, with an optional `#part` and `|label`,
//! and relative links to `.md` files. Code shows syntax, it does not link.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Match, Regex};

/// In a table the bar before the label is written `\|`.
static WIKI: LazyLock<Regex> = LazyLock::new(|| {
    // In one line and with no `[` in it, as the Brain app shows a link: a
    // `[[` left open is text. Only its label may have code in it.
    Regex::new(r"\[\[([^\]\[|#\n`]+?)(?:#[^\]\[|\n`]*)?(?:\\?\|[^\]\[\n]*)?\]\]").unwrap()
});
static FILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\]\(<?([^)>\s]+\.md)(?:#[^)>]*)?>?\)").unwrap());

/// Whether a link's target is no file beside the page.
fn is_elsewhere(target: &str) -> bool {
    static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z]+://").unwrap());
    URL.is_match(target) || target.starts_with(['/', '~'])
}

/// The slugs `body`, the page at `path`, links to as written, each once.
pub fn links(body: &str, path: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (slug, _) in targets(body, path) {
        if !found.contains(&slug) {
            found.push(slug);
        }
    }
    found
}

/// The slug each link in `body`, the page at `path`, is to, and its target as
/// the text has it, without its part and its label.
pub fn targets(body: &str, path: &str) -> Vec<(String, String)> {
    (targets_at(&without_code(body), path).into_iter())
        .map(|(_, slug, target)| (slug, target))
        .collect()
}

/// [`targets`] of a text that has no code, each after the byte its link is
/// at.
pub fn targets_at(text: &str, path: &str) -> Vec<(usize, String, String)> {
    let wiki = (WIKI.captures_iter(text)).map(|link| {
        let target = link[1].trim();
        let at = link.get_match().start();
        (at, slug_of_name(target).to_owned(), target.to_owned())
    });
    let files = FILE.captures_iter(text).filter_map(|link| {
        let target = link.get(1)?.as_str();
        let slug = || slug_of_path(&beside(path, &decoded(target))).to_owned();
        let at = link.get_match().start();
        (!is_elsewhere(target)).then(|| (at, slug(), target.to_owned()))
    });
    (wiki.chain(files))
        .filter(|(_, slug, _)| !slug.is_empty())
        .collect()
}

/// The targets in `body` that would be links were they not broken over lines.
pub fn broken_over_lines(body: &str) -> Vec<String> {
    static OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]\[]*)\]\]").unwrap());
    let text = without_code(body);
    (OPEN.captures_iter(&text))
        .map(|link| link[1].to_owned())
        // Not from one paragraph into the next.
        .filter(|link| link.contains('\n') && link.lines().all(|line| !line.trim().is_empty()))
        .filter_map(|link| {
            let target = link.split(['|', '#']).next()?.trim_end_matches('\\');
            let target = target.split_whitespace().collect::<Vec<_>>().join(" ");
            (!target.is_empty()).then_some(target)
        })
        .collect()
}

/// A page that is moved, by its paths before and after.
pub struct Move<'a> {
    pub from: &'a str,
    pub to: &'a str,
}

/// `text` with its links to the moved page written anew, and how many those
/// are. Relative links were written where the page was at `before`, and must
/// hold at `after`.
pub fn relinked(text: &str, moved: &Move, before: &str, after: &str) -> (String, usize) {
    let (old, new) = (slug_of_path(moved.from), slug_of_path(moved.to));
    let folder = |path: &str| {
        path.rsplit_once('/')
            .map_or("", |(folder, _)| folder)
            .to_owned()
    };
    let mut count = 0;
    let mut write = |part: &str| {
        let wiki = |link: &Captures| {
            let name = &link[1];
            (slug_of_name(name) == old && name.trim() != new).then(|| new.to_owned())
        };
        let file = |link: &Captures| {
            let target = &link[1];
            if is_elsewhere(target) {
                return None;
            }
            let read = decoded(target);
            let meant = beside(before, &read);
            let is_moved = meant == moved.from;
            if !is_moved && folder(before) == folder(after) {
                return None;
            }
            let to = if is_moved { moved.to } else { &meant };
            let next = relative(&folder(after), to);
            (next != *read).then(|| encoded(&next, *read != *target))
        };
        let part = replaced(&WIKI, part, &mut count, wiki);
        replaced(&FILE, &part, &mut count, file)
    };
    let text = (pieces(text).into_iter())
        .map(|piece| match piece {
            Piece::Text(part) => write(part),
            Piece::Fence(code) | Piece::Inline(code) => code.to_owned(),
        })
        .collect();
    (text, count)
}

/// `text` with the first group of each match as `next` has it, if it does.
fn replaced(
    pattern: &Regex,
    text: &str,
    count: &mut usize,
    next: impl Fn(&Captures) -> Option<String>,
) -> String {
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    for link in pattern.captures_iter(text) {
        if let (Some(name), Some(next)) = (link.get(1), next(&link)) {
            out.push_str(&text[at..name.start()]);
            out.push_str(&next);
            at = name.end();
            *count += 1;
        }
    }
    out.push_str(&text[at..]);
    out
}

/// The path to the file `to` from `folder`.
fn relative(folder: &str, to: &str) -> String {
    let of = |path: &str| -> Vec<String> {
        (path.split('/').filter(|part| !part.is_empty()))
            .map(str::to_owned)
            .collect()
    };
    let (folder, to) = (of(folder), of(to));
    let same = (folder.iter().zip(&to)).take_while(|(a, b)| a == b).count();
    let same = same.min(to.len().saturating_sub(1));
    let up = std::iter::repeat_n("..".to_owned(), folder.len() - same);
    up.chain(to[same..].iter().cloned())
        .collect::<Vec<_>>()
        .join("/")
}

/// `path` as a link has it: with `%20`s where it was so or must be.
fn encoded(path: &str, is_encoded: bool) -> String {
    let must = |letter: char| letter.is_whitespace() || "()<>%#".contains(letter);
    if !is_encoded && !path.contains(must) {
        return path.to_owned();
    }
    (path.bytes())
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => char::from(byte).to_string(),
            b'-' | b'_' | b'.' | b'/' | b'~' | b'!' | b'*' | b'\'' | b',' | b'&' | b'=' | b'+'
            | b'@' | b':' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

enum Piece<'a> {
    Text(&'a str),
    /// A fenced block, its fences and their line ends included.
    Fence(&'a str),
    Inline(&'a str),
}

/// A `line` without what it stands in as: its indentation, and the marks of a
/// quote or a list, after which a block of code may open too.
fn bare(line: &str) -> &str {
    static MARKS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[ \t]*(?:>|[-*+][ \t]|\d{1,9}[.)][ \t]))*[ \t]*").unwrap()
    });
    &line[MARKS.find(line).map_or(0, |marks| marks.end())..]
}

/// `body` in its parts, which together are it. A fence that never closes,
/// and a lone backtick, are text, and so is a link with code in its label.
fn pieces(body: &str) -> Vec<Piece<'_>> {
    // Whichever begins first holds the other.
    static INLINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!("{}|`[^`\\n]*`", WIKI.as_str())).unwrap());
    let mut pieces = Vec::new();
    let words = |text, pieces: &mut Vec<_>| {
        let mut at = 0;
        let code = |found: &Match| found.as_str().starts_with('`');
        for code in INLINE.find_iter(text).filter(code) {
            pieces.push(Piece::Text(&text[at..code.start()]));
            pieces.push(Piece::Inline(code.as_str()));
            at = code.end();
        }
        pieces.push(Piece::Text(&text[at..]));
    };
    let mut starts = vec![0];
    starts.extend(body.match_indices('\n').map(|(at, _)| at + 1));
    if starts.last() == Some(&body.len()) {
        starts.pop();
    }
    let count = starts.len();
    starts.push(body.len());
    let line = |at: usize| bare(&body[starts[at]..starts[at + 1]]);
    // Each kind of fence is looked for past `at` once, however many open.
    let (mut at, mut from) = (0, 0);
    let mut never = Vec::new();
    while at < count {
        let fence = (["```", "~~~"].into_iter())
            .find(|fence| line(at).starts_with(fence) && !never.contains(fence));
        let close = fence.and_then(|fence| {
            let close = (at + 1..count).find(|&next| line(next).starts_with(fence));
            if close.is_none() {
                never.push(fence);
            }
            close
        });
        if let Some(close) = close {
            words(&body[from..starts[at]], &mut pieces);
            pieces.push(Piece::Fence(&body[starts[at]..starts[close + 1]]));
            at = close;
            from = starts[close + 1];
        }
        at += 1;
    }
    words(&body[from..], &mut pieces);
    pieces
}

/// `body` without its fenced blocks and inline code, a space or a line's end in
/// their place: what stands around them makes no link.
pub fn without_code(body: &str) -> String {
    (pieces(body).into_iter())
        .map(|piece| match piece {
            Piece::Text(text) => text,
            Piece::Fence(_) => "\n",
            Piece::Inline(_) => " ",
        })
        .collect()
}

/// `body` without its fenced blocks and inline code, every other line where it
/// was.
pub fn blanked(body: &str) -> String {
    let lines = |code: &str| "\n".repeat(code.matches('\n').count());
    (pieces(body).into_iter())
        .map(|piece| match piece {
            Piece::Text(text) => Cow::Borrowed(text),
            Piece::Fence(code) => Cow::Owned(lines(code)),
            Piece::Inline(_) => Cow::Borrowed(" "),
        })
        .collect()
}

/// The slug a link or a command names: the last part of it, without `.md`.
pub fn slug_of_name(name: &str) -> &str {
    let name = name.trim().trim_end_matches('/');
    let last = name.rsplit('/').next().unwrap_or(name);
    match last.len().checked_sub(3) {
        Some(at) if last.is_char_boundary(at) && last[at..].eq_ignore_ascii_case(".md") => {
            &last[..at]
        }
        _ => last,
    }
}

/// A page's slug: its file's name, or its folder's for a `README.md`.
pub fn slug_of_path(path: &str) -> &str {
    let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
    match file.strip_suffix(".md").unwrap_or(file) {
        "README" if !folder.is_empty() => folder.rsplit('/').next().unwrap_or(folder),
        stem => stem,
    }
}

/// The path a relative `target` names from the page at `path`.
fn beside(path: &str, target: &str) -> String {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// `text` with its `%20`s read, or as it is where that gives no text.
pub fn decoded(text: &str) -> Cow<'_, str> {
    if !text.contains('%') {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let byte = (bytes[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .filter(|hex| hex.bytes().all(|digit| digit.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(byte.unwrap_or(bytes[at]));
        at += if byte.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).map_or(Cow::Borrowed(text), Cow::Owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_links_by_slug_and_by_relative_file_outside_code() {
        let body = "[[tiling]] [[folder/Seams.md#cut|the seams]] [[tiling#again]]\n\
                    | [[mast\\|the mast]] | [[keel#top\\|it]] |\n\
                    [part](part.md) [up](../bench/README.md#t) [spaced](<my%20notes.md>)\n\
                    [site](https://x.example/a.md) [host](/srv/x.md) [home](~/x.md) [pic](x.png)\n\
                    ```toml\n[[steps]]\n```\nInline `[[template]]`, a lone ` and [[last]].\n\
                    ~~~\nnever closed [[open]]\n";
        assert_eq!(
            links(body, "knowledge/loops/study/README.md"),
            [
                "tiling", "Seams", "mast", "keel", "last", "open", "part", "bench", "my notes"
            ]
        );
    }

    /// ahjo-j856: one left open is text, and hides no link after it.
    #[test]
    fn a_link_ends_in_its_line_and_holds_no_other() {
        let body = "Left [[ open, then [[mast]].\n\n[[ also [[keel|the\nkeel]] [[hull#a [[b]]\n\
                    [[rig|the [[sail]] [[[boom]]] [[\n\nLater [[rudder|the rudder]].\n";
        let found = ["mast", "b", "sail", "boom", "rudder"];
        assert_eq!(links(body, "notes/rig.md"), found);
    }

    /// What the index counts and what a move writes anew are the same links.
    #[test]
    fn code_is_told_from_links_alike_when_read_and_when_moved() {
        let moved = Move {
            from: "rig/knots.md",
            to: "rig/bends.md",
        };
        let both = |body: &str| {
            let (after, count) = relinked(body, &moved, "rig/rig.md", "rig/rig.md");
            assert_eq!(count, targets(body, "rig/rig.md").len(), "{body}");
            (after, count)
        };
        for (body, after) in [
            ("[[knots|the `x` one]]", "[[bends|the `x` one]]"),
            ("[[knots|a ` b]] and `[[c]]`", "[[bends|a ` b]] and `[[c]]`"),
            (
                "- a\n  ```\n  [[x]]\n  ```\n  [[knots]]",
                "- a\n  ```\n  [[x]]\n  ```\n  [[bends]]",
            ),
            (
                "- ```\n  [[x]]\n  ```\n[[knots]]\n```\n",
                "- ```\n  [[x]]\n  ```\n[[bends]]\n```\n",
            ),
            (
                "> 1. ~~~\n>    [[x]]\n>    ~~~\n[[knots]]",
                "> 1. ~~~\n>    [[x]]\n>    ~~~\n[[bends]]",
            ),
        ] {
            assert_eq!(both(body), (after.into(), 1));
        }
        // Code hides what it holds, and what is around it makes no link.
        for body in [
            "`a [[knots|b` c]]",
            "[[`knots`]]",
            "[`x`[knots]]",
            "[a]`x`(knots.md)",
        ] {
            assert_eq!(both(body), (body.into(), 0));
        }
    }

    #[test]
    fn a_link_broken_over_lines_is_told_within_its_paragraph() {
        let body = "[[knots|the\nknots]] [[my\n  guide#a]] [[mast|the mast]] [[ and\n\nthen ]]\n\
                    [[ open\n[[keel]] `[[a|b` c\nd]]\n\n```\n[[x|y\nz]]\n```\n";
        assert_eq!(broken_over_lines(body), ["knots", "my guide"]);
    }

    #[test]
    fn links_to_a_moved_page_are_written_anew_outside_code() {
        let moved = Move {
            from: "notes/rig/knots.md",
            to: "notes/loops/my guide.md",
        };
        let body = "[[knots]] [[ rig/knots#Bow|the knots]] [[knots-two]] [a](knots.md#bow) \
                    [b](./knots.md) [c](sail.md) [d](https://x.example/knots.md) `[[knots]]`\n\
                    ```\n[[knots]]\n```\n~~~\n[e](../rig/knots.md)\n";
        assert_eq!(
            relinked(body, &moved, "notes/rig/rig.md", "notes/rig/rig.md"),
            (
                "[[my guide]] [[my guide#Bow|the knots]] [[knots-two]] \
                 [a](../loops/my%20guide.md#bow) [b](../loops/my%20guide.md) [c](sail.md) \
                 [d](https://x.example/knots.md) `[[knots]]`\n```\n[[knots]]\n```\n~~~\n\
                 [e](../loops/my%20guide.md)\n"
                    .into(),
                5
            )
        );
        // The page itself: what it names stays where it is.
        assert_eq!(
            relinked(
                "[[knots]] [c](sail.md) [f](knots.md)\n",
                &moved,
                moved.from,
                moved.to
            ),
            (
                "[[my guide]] [c](../rig/sail.md) [f](my%20guide.md)\n".into(),
                3
            )
        );
        let code = "a `b` c\n```\nd\n```\ne\n~~~\nf";
        assert_eq!(without_code(code), "a   c\n\ne\n~~~\nf");
    }

    #[test]
    fn slugs_are_the_file_or_the_folder_of_a_readme() {
        assert_eq!(slug_of_path("a/b/notes.md"), "notes");
        assert_eq!(slug_of_path("a/study/README.md"), "study");
        assert_eq!(slug_of_path("README.md"), "README");
        assert_eq!(slug_of_name(" a/b.MD "), "b");
        assert_eq!(slug_of_name("folder/"), "folder");
        assert_eq!(decoded("a%20b%zz%"), "a b%zz%");
        assert_eq!(decoded("%ff"), "%ff");
    }
}
