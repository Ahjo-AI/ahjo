//! An item's text as the card reads it: every Bead id the board knows,
//! written in the prose, becomes a link that selects that Bead (CHROTE's
//! `BeadText`), and so does every path to a file, in code or not. Other
//! code, links and addresses stay as written.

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

/// A file's path, the line and column named after it included: whole from
/// the top, or from the project's folder with a folder in it.
fn is_file(word: &str) -> bool {
    let (path, _) = split_place(word);
    let is_plain = |c: char| c.is_alphanumeric() || "/-._+@".contains(c);
    let Some((folders, name)) = path.rsplit_once('/') else {
        return false;
    };
    let Some((stem, end)) = name.rsplit_once('.') else {
        return false;
    };
    let is_end = (1..=10).contains(&end.len())
        && end.chars().all(|c| c.is_ascii_alphanumeric())
        && end.chars().any(|c| c.is_ascii_alphabetic());
    let is_under = |f: &str| !f.is_empty() && f != "..";
    let mut folders = folders.strip_prefix('/').unwrap_or(folders).split('/');
    let is_top = path.starts_with('/') && path.matches('/').count() == 1;
    is_end && !stem.is_empty() && path.chars().all(is_plain) && (is_top || folders.all(is_under))
}

/// A path apart from the line, and column on it, named after it.
pub fn split_place(word: &str) -> (&str, Option<&str>) {
    let is_number = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit());
    match word.split_once(':') {
        Some((path, place)) if place.splitn(2, ':').all(is_number) => (path, Some(place)),
        _ => (word, None),
    }
}

/// How much of `rest`, at the start of a word, is a file's path.
fn file_len(rest: &str) -> Option<usize> {
    let len = rest
        .find(|c: char| c.is_whitespace() || "()[]{}<>\"'`,;|*".contains(c))
        .unwrap_or(rest.len());
    let word = rest[..len].trim_end_matches(['.', ':', '!', '?']);
    is_file(word).then_some(word.len())
}

fn link_line(line: &str, is_id: &dyn Fn(&str) -> bool, out: &mut String) {
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        // A file named in code is a link too.
        if let Some(code) = rest.strip_prefix('`')
            && let Some((code, _)) = code.split_once('`')
            && is_file(code)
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
        if !after_word && let Some(len) = file_len(rest) {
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
            "kit/app-kit/src/panel.rs:12:5",
            "kit/app-kit/src/panel.rs:12",
        ] {
            assert!(is_linked(path), "{path}");
        }
        for text in [
            "and/or, 24/7.5, GPL-2.0/3.0 and `/srv/ahjo`",
            "`cat a/b.rs c.rs`, panel.rs, ../up/x.rs, https://x.y/a/b.html",
            "[the glossary](docs/GLOSSARY.md)",
        ] {
            assert_eq!(link_ids(text, &none), text);
        }
    }
}
