//! What a page links to: `[[slug]]`, with an optional `#part` and `|label`,
//! and relative links to `.md` files. Code shows syntax, it does not link.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Match, Regex};

/// In a table the bar before the label is written `\|`.
static WIKI: LazyLock<Regex> = LazyLock::new(|| {
    // In one line and with no `[` in it, as the Brain app shows a link: a
    // `[[` left open is text. Only its label may have code in it.
    Regex::new(r"\[\[([^\]\[|#\n`\x00]+?)(?:#[^\]\[|\n`\x00]*)?(?:\\?\|[^\]\[\n\x00]*)?\]\]")
        .unwrap()
});
static FILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\]\(<?([^)>\s\x00]+\.md)(?:#[^)>\x00]*)?>?\)").unwrap());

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

/// The lines of `body`, from 0, at which a link begins that is none because it
/// is broken over lines.
pub fn broken_over_lines(body: &str) -> Vec<usize> {
    static OPEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[\[([^\]\[|#\x00]+)[^\]\[]*\]\]").unwrap());
    let text = blanked(body);
    (OPEN.captures_iter(&text))
        .filter(|link| !link[1].trim().is_empty())
        .map(|link| link.get_match())
        // Not from one paragraph into the next.
        .filter(|link| {
            let mut lines = link.as_str().lines();
            link.as_str().contains('\n') && lines.all(|line| !line.trim().is_empty())
        })
        .map(|link| text[..link.start()].matches('\n').count())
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

/// Stands where code was in a text without it: no link goes on across it.
pub const CODE: char = '\0';

/// The line that opens a block of code.
struct Fence<'a> {
    /// What the line has before it: indentation, marks of a quote or a list.
    before: &'a str,
    /// How far in, in its quote, a line of what it is in stands.
    wide: usize,
    mark: char,
    len: usize,
}

/// As the Brain app reads one: backticks with another after them on the line
/// are code in a text.
fn fence(line: &str) -> Option<Fence<'_>> {
    static OPEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^((?:[ \t]*(?:>|[-*+][ \t]|\d{1,9}[.)][ \t]))*[ \t]*)(`{3,}|~{3,})(.*)")
            .unwrap()
    });
    if !line.contains("```") && !line.contains("~~~") {
        return None;
    }
    let (_, [before, marks, info]) = OPEN.captures(line)?.extract();
    let mark = marks.chars().next()?;
    (!(mark == '`' && info.contains('`'))).then_some(Fence {
        before,
        wide: wide_in(before),
        mark,
        len: marks.len(),
    })
}

/// How far in the lines of an item stand whose code opens after `before`:
/// two past its mark, as the Brain app has it, or as far as the fence does.
fn wide_in(before: &str) -> usize {
    let inner = before.rsplit_once('>').map_or(before, |(_, inner)| {
        inner.strip_prefix(' ').unwrap_or(inner)
    });
    let marks = inner.trim_end();
    if marks.is_empty() {
        return wide(inner);
    }
    let last = marks.rfind([' ', '\t']).map_or(0, |at| at + 1);
    wide(&marks[..last]) + 2
}

/// How wide the start of a line is.
fn wide(start: &str) -> usize {
    (start.chars()).fold(0, |wide, letter| match letter {
        '\t' => wide + 4 - wide % 4,
        _ => wide + 1,
    })
}

/// `line` past the marks of the quotes that `before` has, if it is in them.
fn quoted<'a>(mut line: &'a str, before: &str) -> Option<&'a str> {
    for _ in before.matches('>') {
        let inner = line.trim_start_matches([' ', '\t']).strip_prefix('>')?;
        line = inner.strip_prefix(' ').unwrap_or(inner);
    }
    Some(line)
}

/// The line that closes the block `open` opens, or where the search for it
/// ended. What the block is in ends at a line less far in, unless the next
/// fence like it closes it in there. Until then one less far in may, too.
fn closing<'a>(
    lines: impl Iterator<Item = (usize, &'a str)>,
    open: &Fence,
) -> Result<usize, usize> {
    let (mut is_left, mut end) = (false, 0);
    for (at, line) in lines {
        end = at;
        let Some(line) = quoted(line, open.before) else {
            return Err(at);
        };
        let marks = line.trim();
        let space = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
        let is_in = marks.is_empty() || wide(space) >= open.wide;
        let is_closing = marks.len() >= open.len && marks.chars().all(|mark| mark == open.mark);
        if is_closing && (is_in || !is_left) {
            return Ok(at);
        }
        is_left |= !is_in;
        if is_left && fence(line).is_some_and(|f| f.mark == open.mark && f.len >= open.len) {
            return Err(at);
        }
    }
    Err(end + 1)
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
    let line = |at: usize| &body[starts[at]..starts[at + 1]];
    let (mut at, mut from) = (0, 0);
    // The fences that never close, each with the line its search ended at: one
    // like it before that line is not looked for again.
    let mut never: Vec<(Fence, usize)> = Vec::new();
    while at < count {
        never.retain(|(_, end)| at < *end);
        let open = fence(line(at)).filter(|open| {
            !(never.iter()).any(|(other, _)| {
                (open.before, open.mark, open.len) == (other.before, other.mark, other.len)
            })
        });
        if let Some(open) = open {
            let close = closing((at + 1..count).map(|next| (next, line(next))), &open);
            match close {
                Ok(close) => {
                    words(&body[from..starts[at]], &mut pieces);
                    pieces.push(Piece::Fence(&body[starts[at]..starts[close + 1]]));
                    at = close;
                    from = starts[close + 1];
                }
                Err(end) => never.push((open, end)),
            }
        }
        at += 1;
    }
    words(&body[from..], &mut pieces);
    pieces
}

/// `body` without its fenced blocks and inline code, [`CODE`] in their place.
pub fn without_code(body: &str) -> String {
    let without = |code: &str| if code.contains('\n') { "\n" } else { "" };
    replaced_code(body, |code| format!("{CODE}{}", without(code)))
}

/// [`without_code`] with every other line where it was.
pub fn blanked(body: &str) -> String {
    replaced_code(body, |code| {
        format!("{CODE}{}", "\n".repeat(code.matches('\n').count()))
    })
}

fn replaced_code(body: &str, put: impl Fn(&str) -> String) -> String {
    (pieces(body).into_iter())
        .map(|piece| match piece {
            Piece::Text(text) => Cow::Borrowed(text),
            Piece::Fence(code) | Piece::Inline(code) => Cow::Owned(put(code)),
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
            "[[knots#the `x` part]]",
            "[[knots `x`|label]]",
            "[[knots|a `[` b]]",
            "[a](knots.md#`x`)",
            "[[kno`x`ts]]",
            "[a](knots.md#\n```\nx\n```\n)",
        ] {
            assert_eq!(both(body), (body.into(), 0));
        }
    }

    #[test]
    fn a_block_of_code_ends_with_its_own_fence_or_with_what_it_is_in() {
        for (body, found) in [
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
        ] {
            let links = targets(body, "rig/rig.md");
            assert_eq!(
                links,
                vec![("knots".into(), "knots".into()); found],
                "{body}"
            );
        }
    }

    /// On pages made up of what links and code are written with, by a rule that
    /// makes the same ones each time. Both sides are told what code is by
    /// [`pieces`], so this does not prove where a block of code ends.
    #[test]
    fn a_move_writes_the_links_the_index_counts_and_nothing_else() {
        const PARTS: [&str; 27] = [
            "[[knots",
            "[[knots]]",
            "[[",
            "]]",
            "[",
            "]",
            "|",
            "#",
            "`",
            "a",
            " ",
            "\n",
            "\n\n",
            "\n```\n",
            "\n~~~\n",
            "\n````",
            "  ",
            "> ",
            "- ",
            "1. ",
            "](knots.md",
            ")",
            "\\",
            "\n  ```sh\n",
            "`x`",
            "\n> ```",
            "\n- ```",
        ];
        let moved = Move {
            from: "rig/knots.md",
            to: "rig/bends.md",
        };
        let page = "rig/rig.md";
        let (mut seed, mut counted) = (1_u64, 0);
        for _ in 0..20_000 {
            let mut body = String::new();
            for _ in 0..16 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                body += PARTS[(seed >> 33) as usize % PARTS.len()];
            }
            let to = |body: &str, slug: &str| {
                let links = targets(body, page).into_iter();
                links.filter(|(to, _)| to == slug).count()
            };
            let (after, count) = relinked(&body, &moved, page, page);
            assert_eq!(count, to(&body, "knots"), "{body:?}");
            assert_eq!(
                (to(&after, "knots"), to(&after, "bends")),
                (0, count),
                "{body:?}"
            );
            assert_eq!(after.matches("bends").count(), count, "{body:?}");
            // The spaces around a name go with it.
            let bare = |text: &str| text.replace("bends", "knots").replace(' ', "");
            assert_eq!(bare(&after), bare(&body), "{body:?}");
            counted += count;
        }
        assert!(counted > 5_000, "{counted}");
    }

    #[test]
    fn a_link_broken_over_lines_is_told_within_its_paragraph() {
        let body = "[[knots|the\nknots]] [[my\n  guide#a]] [[mast|the mast]] [[ and\n\nthen ]]\n\
                    [[ open\n[[keel]] `[[a|b` c\nd]]\n\n```\n[[x|y\nz]]\n```\n";
        assert_eq!(broken_over_lines(body), [0, 1]);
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
        assert_eq!(without_code(code), "a \0 c\n\0\ne\n~~~\nf");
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
