//! An item's text as the card reads it: every Bead id the board knows,
//! written in the prose, becomes a link that selects that Bead (CHROTE's
//! `BeadText`), and so does every path to a file, in code or not. Other
//! code, links and addresses stay as written.

use ahjo_app_kit::text::paths;

/// The scheme of a link to a Bead by its id.
pub const BEAD_LINK: &str = "bead-id:";

/// The scheme of a link to a file by its path, as the text writes it.
pub const FILE_LINK: &str = "file-path:";

/// `body` with each word `is_id` accepts written as a Markdown link
/// `[id](bead-id:id)`, and each path to a file as `[path](file-path:path)`.
pub fn link_ids(body: &str, is_id: &dyn Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(body.len());
    let mut fenced = false;
    for line in body.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            out.push_str(line);
            continue;
        }
        if fenced {
            out.push_str(line);
        } else {
            link_line(line, is_id, &mut out);
        }
    }
    out
}

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')
}

/// The file `word` begins with, and how much of it names that: a path from
/// the top or from home, or one from the project's folder with a folder in
/// it, which a word like `and/or` is told from by the end of its name.
pub fn file(word: &str) -> Option<(paths::Found, usize)> {
    let is_whole = word.starts_with('/') || word.starts_with("~/");
    let read = |text: &str| paths::find(text).into_iter().find(|f| f.range.start == 0);
    let (found, len) = if is_whole {
        let found = read(word)?;
        let len = found.range.len();
        (found, len)
    } else {
        // Read as if its folder were the top.
        let mut found = read(&format!("/{word}"))?;
        found.path.remove(0);
        let len = found.range.len() - 1;
        (found, len)
    };
    let (folders, name) = found.path.rsplit_once('/')?;
    let (stem, end) = name.rsplit_once('.')?;
    let is_end = (1..=10).contains(&end.len())
        && end.chars().all(|c| c.is_ascii_alphanumeric())
        && end.chars().any(|c| c.is_ascii_alphabetic());
    // `CONFIG=/srv/a.toml` sets something to a path.
    let is_whole_word = is_whole || !found.path.contains('=');
    let is_climbing = folders.split('/').any(|f| f == "..");
    let is_file = is_end && is_whole_word && !stem.is_empty() && !is_climbing;
    (is_file && (is_whole || !folders.is_empty())).then_some((found, len))
}

/// A path starts a word: after a space, a bracket, a quote or the like, or
/// a mark of emphasis that does. `areas/*/a.rs` and `$HOME/a.rs` name none.
fn may_start_path(before: &str) -> bool {
    let last = before.trim_end_matches(['*', '_']).chars().next_back();
    last.is_none_or(|c| c.is_whitespace() || "([\"'“”‘’–—|,;".contains(c))
}

fn first_word(rest: &str) -> &str {
    let end = rest.find(|c: char| c.is_whitespace() || "()[]{}<>\"'`,;|*".contains(c));
    &rest[..end.unwrap_or(rest.len())]
}

/// The file a link leads to: one of ours, or one written in Markdown, whose
/// part after `#` Files has no place for.
pub fn linked_file(link: &str) -> Option<paths::Found> {
    let written = link.strip_prefix(FILE_LINK).unwrap_or(link);
    let path = written.split('#').next().unwrap_or_default();
    if path.is_empty() || path.contains("://") {
        return None;
    }
    if let Some((file, _)) = file(path) {
        return Some(file);
    }
    // One in the project's own folder, with its line.
    if let Some((mut file, _)) = file(&format!("./{path}")) {
        file.path = file.path.split_off(2);
        return Some(file);
    }
    // Named with no folder or no end, which only a link may be.
    (!path.contains(':')).then(|| paths::Found {
        range: 0..path.len(),
        path: path.to_owned(),
        line: None,
        column: None,
    })
}

fn link_line(line: &str, is_id: &dyn Fn(&str) -> bool, out: &mut String) {
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        // A file named in code is a link too.
        if let Some(code) = rest.strip_prefix('`')
            && let Some((code, _)) = code.split_once('`')
            && file(code).is_some_and(|(_, len)| len == code.len())
        {
            out.push_str(&format!("[{code}]({FILE_LINK}{code})"));
            i += code.len() + 2;
            continue;
        }
        // Kept whole: a code span, a link, an address.
        let kept = if let Some(code) = rest.strip_prefix('`') {
            code.find('`').map(|e| e + 2)
        } else if rest.starts_with('[') {
            rest.find("](")
                .and_then(|c| rest[c..].find(')').map(|e| c + e + 1))
        } else if rest.starts_with("http://") || rest.starts_with("https://") {
            Some(rest.find(char::is_whitespace).unwrap_or(rest.len()))
        } else {
            None
        };
        if let Some(n) = kept {
            out.push_str(&rest[..n]);
            i += n;
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        let after_word = line[..i]
            .chars()
            .next_back()
            .is_some_and(|p| word_char(p) || p == '/' || p == '#');
        // `CONFIG=/srv/a.toml` names one from the top, never a part of one.
        let is_set = line[..i].ends_with('=') && rest.starts_with(['/', '~']);
        if (is_set || may_start_path(&line[..i]))
            && let Some((_, len)) = file(first_word(rest))
            // `**/a/b.rs` is a pattern, unless the marks close after it.
            && !(rest.starts_with('/')
                && line[..i].ends_with('*')
                && !rest[len..].starts_with('*'))
        {
            let path = &rest[..len];
            out.push_str(&format!("[{path}]({FILE_LINK}{path})"));
            i += len;
            continue;
        }
        if word_char(c) && !after_word {
            let len = rest.find(|c: char| !word_char(c)).unwrap_or(rest.len());
            let word = rest[..len].trim_end_matches(['.', '-', '_']);
            if word.contains('-') && is_id(word) {
                out.push_str(&format!("[{word}]({BEAD_LINK}{word})"));
                i += word.len();
                continue;
            }
            out.push_str(&rest[..len]);
            i += len;
            continue;
        }
        out.push(c);
        i += c.len_utf8();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_the_ids_the_board_knows_and_leaves_code_links_and_addresses() {
        let known = |w: &str| matches!(w, "ctx-xvl" | "library-zvi.1");
        let text = "Waits on ctx-xvl. See library-zvi.1, not ctx-gone; `ctx-xvl` in code, \
                    [ctx-xvl](https://x/ctx-xvl) and https://x/ctx-xvl stay.\n```\nctx-xvl\n```\n";
        assert_eq!(
            link_ids(text, &known),
            "Waits on [ctx-xvl](bead-id:ctx-xvl). See [library-zvi.1](bead-id:library-zvi.1), \
             not ctx-gone; `ctx-xvl` in code, [ctx-xvl](https://x/ctx-xvl) and \
             https://x/ctx-xvl stay.\n```\nctx-xvl\n```\n"
        );
    }

    #[test]
    fn links_the_files_a_text_names_in_code_or_not() {
        let none = |_: &str| false;
        let is_linked = |path: &str| {
            let link = format!("[{path}]({FILE_LINK}{path})");
            let plain = link_ids(&format!("See {path}, then ({path})."), &none);
            let code = link_ids(&format!("In `{path}`."), &none);
            plain == format!("See {link}, then ({link}).") && code == format!("In {link}.")
        };
        for path in [
            "/srv/ahjo/VISION.md",
            "/notes.txt",
            "~/notes/plan.md",
            "kit/app-kit/src/panel.rs:12:5",
            "kit/app-kit/src/panel.rs:12",
        ] {
            assert!(is_linked(path), "{path}");
        }
        for text in [
            "and/or, 24/7.5, GPL-2.0/3.0 and `/srv/ahjo`",
            "`cat a/b.rs c.rs`, panel.rs, ../up/x.rs, https://x.y/a/b.html",
            "CONFIG=/srv, year=2024/part.csv, **/src/x.rs, areas/*/app/lib.rs, <tree>/src/x.rs, $HOME/notes/a.md, {a}/src/x.rs",
            "[the glossary](docs/GLOSSARY.md)",
        ] {
            assert_eq!(link_ids(text, &none), text);
        }
        let leads_to = |link: &str| linked_file(link).map(|f| (f.path, f.line));
        assert_eq!(leads_to("docs/a.md#part"), Some(("docs/a.md".into(), None)));
        assert_eq!(leads_to("kit/a.rs:12"), Some(("kit/a.rs".into(), Some(12))));
        assert_eq!(leads_to("README.md:3"), Some(("README.md".into(), Some(3))));
        assert_eq!(leads_to("LICENSE"), Some(("LICENSE".into(), None)));
        for elsewhere in ["https://x.y/a/b.html", "mailto:a@b.c", "#part"] {
            assert_eq!(leads_to(elsewhere), None, "{elsewhere}");
        }
    }
}
