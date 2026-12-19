//! What a page links to: `[[slug]]`, with an optional `#part` and `|label`,
//! and relative links to `.md` files. Code shows syntax, it does not link.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

/// The slugs `body`, the page at `path`, links to as written, each once.
pub fn links(body: &str, path: &str) -> Vec<String> {
    static WIKI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[\[([^\]|#]+)(?:#[^\]|]*)?(?:\|[^\]]*)?\]\]").unwrap());
    static FILE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\]\(<?([^)>\s]+\.md)(?:#[^)>]*)?>?\)").unwrap());
    static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z]+://").unwrap());
    let text = without_code(body);
    let wiki = (WIKI.captures_iter(&text)).map(|link| slug_of_name(&link[1]).to_owned());
    let files = FILE.captures_iter(&text).filter_map(|link| {
        let target = link.get(1)?.as_str();
        let is_elsewhere = URL.is_match(target) || target.starts_with(['/', '~']);
        (!is_elsewhere).then(|| slug_of_path(&beside(path, &decoded(target))).to_owned())
    });
    let mut found: Vec<String> = Vec::new();
    for slug in wiki.chain(files) {
        if !slug.is_empty() && !found.contains(&slug) {
            found.push(slug);
        }
    }
    found
}

/// `body` without its fenced blocks and inline code. A fence that never
/// closes, and a lone backtick, are text.
pub fn without_code(body: &str) -> String {
    static INLINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`[^`\n]*`").unwrap());
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    // Each kind of fence is looked for past `at` once, however many open.
    let mut text = String::with_capacity(body.len());
    let mut at = 0;
    let mut never = Vec::new();
    while at < lines.len() {
        let fence = (["```", "~~~"].into_iter())
            .find(|fence| lines[at].starts_with(fence) && !never.contains(fence));
        let close = fence.and_then(|fence| {
            let close = (at + 1..lines.len()).find(|&line| lines[line].starts_with(fence));
            if close.is_none() {
                never.push(fence);
            }
            close
        });
        match close {
            Some(close) => {
                text.push('\n');
                at = close + 1;
            }
            None => {
                text.push_str(lines[at]);
                at += 1;
            }
        }
    }
    INLINE.replace_all(&text, "").into_owned()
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
                    [part](part.md) [up](../bench/README.md#t) [spaced](<my%20notes.md>)\n\
                    [site](https://x.example/a.md) [host](/srv/x.md) [home](~/x.md) [pic](x.png)\n\
                    ```toml\n[[steps]]\n```\nInline `[[template]]`, a lone ` and [[last]].\n\
                    ~~~\nnever closed [[open]]\n";
        assert_eq!(
            links(body, "knowledge/loops/study/README.md"),
            [
                "tiling", "Seams", "last", "open", "part", "bench", "my notes"
            ]
        );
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
