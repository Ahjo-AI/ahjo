//! Whether a text shows something its words alone do not give. The Desk
//! draws Markdown, so what counts is what the Markdown says, and not what
//! its letters look like: `vec![1]` is no picture, and a link whose target
//! is on the next line is one.

use std::sync::LazyLock;

use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, Parser, Tag, TextMergeStream};
use regex::Regex;

/// What the file of a picture or a clip ends in.
const PICTURES: &[&str] = &[
    "png", "apng", "jpg", "jpeg", "jfif", "gif", "webp", "avif", "heic", "heif", "svg", "bmp",
    "ico", "tif", "tiff", "mp4", "m4v", "webm", "mov", "mkv", "avi", "ogv",
];

/// What the file of a page to look at ends in. One on the web is something
/// to read, as documentation and papers are.
const PAGES: &[&str] = &["html", "htm", "pdf"];

/// How an address on the web starts, and one of a file.
const WEB: &[&str] = &["https://", "http://", "www.", "//"];
const FILE: &str = "file://";

/// HTML that puts something in the page: a tag, or CSS that names a file.
static EMBEDS: LazyLock<Regex> = LazyLock::new(|| {
    let tags = "img|image|picture|source|video|audio|svg|canvas|object|embed|iframe|frame";
    Regex::new(&format!(
        r"(?i)<(?:{tags})\b|\burl\s*\(|\bimage-set\s*\(|@import\b"
    ))
    .expect("the pattern is good")
});

/// What an HTML tag's attribute leads to.
static LEADS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(?:href|src|data|poster|background)\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)"#)
        .expect("the pattern is good")
});

/// Whether `markdown` shows a picture, a clip or a page, or links to one.
pub fn are_in(markdown: &str) -> bool {
    let mut html = String::new();
    for event in TextMergeStream::new(Parser::new(markdown)) {
        match event {
            Event::Start(Tag::Image { .. }) => return true,
            Event::Start(Tag::Link { dest_url, .. }) if is_one(&dest_url) => return true,
            // The Desk makes a link of an address in the text.
            Event::Text(text) if addresses(&text).any(is_one) => return true,
            Event::Html(tag) | Event::InlineHtml(tag) => html += &tag,
            _ => {}
        }
    }
    let mut leads = LEADS.captures_iter(&html);
    EMBEDS.is_match(&html) || leads.any(|found| is_one(found[1].trim_matches(['"', '\''])))
}

/// The addresses written in `text`, on the web or of files.
fn addresses(text: &str) -> impl Iterator<Item = &str> {
    let ends = |c: char| c.is_whitespace() || "<>()\"'“”".contains(c);
    let words = text.split(ends).filter_map(|word| {
        let starts = WEB[..3].iter().chain([&FILE]);
        let at = starts.filter_map(|start| word.find(start)).min()?;
        Some(word[at..].trim_end_matches(['.', ',', ';', ':', '!', '*', '_']))
    });
    words.filter(|address| !address.is_empty())
}

/// Whether a link's `target` is one: by its path, or by a file its query
/// names.
fn is_one(target: &str) -> bool {
    let target = target.trim();
    let starts = |with: &str| {
        let start = target.get(..with.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(with))
    };
    let is_on_web = WEB.iter().any(|start| starts(start));
    starts("data:")
        || target.split(['?', '#', '&', '=']).any(|part| {
            let part = percent_decode_str(part).decode_utf8_lossy().to_lowercase();
            let end = part.trim_end().rsplit_once('.');
            end.is_some_and(|(_, end)| {
                PICTURES.contains(&end) || (!is_on_web && PAGES.contains(&end))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::are_in;

    #[test]
    fn what_markdown_shows_or_links_to_is_found() {
        for text in [
            "![The lamp](lamp)",
            "![The lamp][1]\n\n[1]: lamp",
            "[it](/shots/Lamp.PNG \"by day\")",
            "[it](\n  shots/lamp.png)",
            "[it](<shots/the lamp.webp>)",
            "[it][1]\n\n[1]:\n  shots/lamp.webp",
            "[it](shots/lamp%2Epng)",
            "[it](shots/lamp.%70ng?v=2#top)",
            "[it](/view?file=lamp.mp4&x=1)",
            "[it](data:image/png;base64,AAAA)",
            "[a](a.html) or [b](b.pdf)",
            "[b](b.pdf)",
            "[c](c.m4v)",
            "[d](d.HEIC)",
            "| a |\n|---|\n| [it](lamp.gif) |",
            "- see\n  > [it](lamp.gif)",
            "<https://a.example/lamp.jpg>",
            "[e](e.ogv)",
            "[a](file:///shots/a.html)",
            "It is at file:///shots/a.html now",
            "See www.a.example/lamp.png",
            "[it](HTTPS://a.example/lamp.png)",
            "Look at https://a.example/my_lamp.jpg, please",
            "<img\n src=lamp>",
            "Text <video src=x></video>",
            "<object data=x></object>",
            "<embed src=x>",
            "<IFRAME src=x></IFRAME>",
            "<div style=\"background:\n url(x)\">a</div>",
            "<style>\n\np { background: url( 'x' ) }\n</style>",
            "<a\nhref='lamp%2epng'>it</a>",
        ] {
            assert!(are_in(text), "{text}");
        }
    }

    #[test]
    fn words_and_code_that_only_look_like_it_are_not() {
        for text in [
            "",
            "let all = vec![1, 2];",
            "`vec![one](lamp.png)`",
            "```\n![The lamp](lamp.png)\n<img src=lamp.png>\n```",
            "    ![The lamp](lamp.png)",
            "Written to lamp.png and `<img>`",
            "[the plan](plan.md) and https://a.example/plans/2.",
            "[png](notes/png)",
            "[the docs](https://a.example/guide/index.html#top)",
            "[a paper](http://a.example/2031.01234.pdf) and <https://a.example/b.htm>",
            "https://a.example/c.html, www.a.example/d.pdf",
            "[e](//a.example/e.html)",
            "A `Vec<T>` or Vec<T>, and <b>bold</b><br>",
            "It curls (as wire does)",
        ] {
            assert!(!are_in(text), "{text}");
        }
    }
}
