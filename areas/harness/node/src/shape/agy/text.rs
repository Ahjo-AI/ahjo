//! How `agy` 1.6.3 takes the text of a file: the front matter of skills and
//! rules, as the YAML library of Go reads it into a skill, and JSON, as each
//! kind of its files allows. Every case in the tests was given to `agy`.

use super::super::unread;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// The key of a skill that waits to be asked for.
pub const ASKED: &str = "disable-model-invocation";

/// What the front matter of a skill or, with these `globs`, of a rule says;
/// none when there is none or `agy` cannot read it.
pub fn front(text: &str, globs: &[&str]) -> Option<BTreeMap<String, String>> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let lines: Vec<&str> = lines.collect();
    let end = lines.iter().position(|line| line.trim_end() == "---")?;
    fields(&lines[..end], globs)
}

/// These lines of front matter as `agy` reads them: they are YAML, or are
/// not only for a colon in the one line of a description or for what a glob
/// opens with. Lists and tables stay as they are written.
fn fields(lines: &[&str], globs: &[&str]) -> Option<BTreeMap<String, String>> {
    let deeper = |line: &str| line.trim().is_empty() || line.starts_with([' ', '\t']);
    let mut out = BTreeMap::new();
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        at += 1;
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let parts = line.split_once(": ").or_else(|| line.split_once(":\t"));
        let last = || line.trim_end().strip_suffix(':').map(|key| (key, ""));
        let (key, value) = parts.or_else(last)?;
        let value = Some(value.trim()).filter(|value| !value.starts_with('#'));
        let value = value.unwrap_or_default();
        let start = at;
        while lines
            .get(at)
            .is_some_and(|line| deeper(line) || value.is_empty() && line.starts_with("- "))
        {
            at += 1;
        }
        // Quoted text, a list or a table goes on to its end, wherever its
        // lines start.
        let said = std::iter::once(value).chain(lines[start..].iter().map(|line| line.trim()));
        let mut opens = said.clone().take(at - start + 1);
        let opens = opens.find(|line| !line.is_empty());
        if let Some(end) = opens.and_then(end_of) {
            let chars = said.flat_map(|line| line.chars().chain(['\n']));
            at = at.max(start + closed(chars, end)?.breaks);
        }
        let mut below: Vec<&str> = lines[start..at].iter().map(|line| line.trim()).collect();
        below.retain(|line| !line.is_empty());
        if deeper(key) {
            return None;
        }
        let key = key.trim_end();
        let bare = ['"', '\'']
            .iter()
            .find_map(|quote| key.strip_prefix(*quote)?.strip_suffix(*quote));
        let key = bare.unwrap_or(key);
        let glob = globs.contains(&key);
        let said = if glob && !value.starts_with(['[', '{', '"', '\'']) && !value.is_empty() {
            (below.is_empty() && !paired(value)).then(|| value.to_owned())
        } else {
            read_value(key, value, &below, glob)
        }?;
        if key == ASKED && globs.is_empty() && !flag(value, &said) {
            return None;
        }
        if out.insert(key.to_owned(), said).is_some() {
            return None;
        }
    }
    Some(out)
}

/// Whether `said`, written as `value`, is a yes or a no to `agy`: in quotes
/// `true` and `false` are neither.
fn flag(value: &str, said: &str) -> bool {
    let said = said.to_lowercase();
    ["y", "yes", "on", "n", "no", "off"].contains(&&*said)
        || !value.starts_with(['"', '\'']) && ["", "true", "false"].contains(&&*said)
}

/// Whether plain text would be a key and its value to YAML.
fn paired(text: &str) -> bool {
    text.contains(": ") || text.ends_with(':')
}

/// Plain text without the comment after it.
fn uncommented(text: &str) -> &str {
    let mut before = 'x';
    for (at, c) in text.char_indices() {
        if c == '#' && before.is_whitespace() {
            return text[..at].trim_end();
        }
        before = c;
    }
    text
}

/// `value` and the lines `below` it as the value of `key`, on one line; none
/// when they can be none. It may be no list and no table when it is `text`.
fn read_value(key: &str, value: &str, below: &[&str], text: bool) -> Option<String> {
    let text = text || ["name", "description"].contains(&key);
    let over = |rest: &str| rest.trim().is_empty() || rest.trim_start().starts_with('#');
    let whole = [&[value], below].concat().join("\n");
    let plain = |lines: &[&str]| {
        let lines: Vec<&str> = lines.iter().map(|line| uncommented(line)).collect();
        let said = lines.join(" ").trim().to_owned();
        // It may be named (`&a`) or say its type (`!a`).
        let said = match said.split_once(' ') {
            Some((_, said)) if value.starts_with(['&', '!']) => said.to_owned(),
            _ => said,
        };
        let none = ["~", "null", "Null", "NULL"].contains(&&*said);
        if none { String::new() } else { said }
    };
    let mut rest = value.chars();
    let good = match rest.next() {
        None => !text || !below.iter().any(|x| x.starts_with("- ") || paired(x)),
        Some(quote @ ('"' | '\'')) => {
            let end = closed(whole.chars(), quote)?.bytes;
            let said = unquoted(&whole[1..end - 1], quote);
            return said.filter(|_| over(&whole[end..]));
        }
        Some('[' | '{') => {
            !text && closed(whole.chars(), ']').is_some_and(|end| over(&whole[end.bytes..]))
        }
        Some('|' | '>') => {
            let good = rest
                .take_while(|c| *c != ' ')
                .all(|c| c.is_ascii_digit() || "+-".contains(c))
                && value.split_once(' ').is_none_or(|(_, rest)| over(rest));
            return good.then(|| below.join(" "));
        }
        Some('@' | '`' | '%' | '*' | ',' | ']' | '}') => false,
        Some('-' | '?') if matches!(rest.next(), None | Some(' ')) => false,
        Some(_) if paired(uncommented(value)) => {
            // Taken as it stands, comment and all.
            return (key == "description" && below.is_empty()).then(|| value.to_owned());
        }
        Some(_) => !below.iter().any(|x| paired(x)),
    };
    good.then(|| plain(&[&[value], below].concat()))
}

/// The text between two of `quote`, each break and tab in it a space; none
/// for an escape YAML does not have.
fn unquoted(text: &str, quote: char) -> Option<String> {
    if quote == '\'' {
        return Some(text.replace("''", "'").replace('\n', " "));
    }
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(if c == '\n' { ' ' } else { c });
            continue;
        }
        match chars.next()? {
            c @ ('"' | '\'' | '\\' | ' ') => out.push(c),
            'n' | 'r' | 't' | 'v' | 'f' | 'N' | 'L' | 'P' | '_' | '\t' => out.push(' '),
            '\n' | '0' | 'a' | 'b' | 'e' => {}
            c @ ('x' | 'u' | 'U') => {
                let digits = match c {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let code: String = chars.by_ref().take(digits).collect();
                out.push(char::from_u32(u32::from_str_radix(&code, 16).ok()?)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// What ends a value that opens like this line, when it may take several
/// lines: its quote, or `]` for a list or table.
fn end_of(line: &str) -> Option<char> {
    match line.chars().next()? {
        '[' | '{' => Some(']'),
        quote @ ('"' | '\'') => Some(quote),
        _ => None,
    }
}

/// Where quoted text, a list or a table ends.
struct End {
    bytes: usize,
    /// The line breaks before it.
    breaks: usize,
}

/// Where what opens `text` ends, none when it does not; `end` as `end_of`
/// says.
fn closed(text: impl Iterator<Item = char>, end: char) -> Option<End> {
    let mut chars = text.peekable();
    let mut at = End {
        bytes: 0,
        breaks: 0,
    };
    let (mut depth, mut before, mut quote) = (0, ' ', None);
    let (mut escaped, mut comment) = (false, false);
    while let Some(c) = chars.next() {
        at.bytes += c.len_utf8();
        at.breaks += usize::from(c == '\n');
        let last = std::mem::replace(&mut before, c);
        if escaped || comment {
            escaped = false;
            comment = comment && c != '\n';
            continue;
        }
        match (quote, c) {
            (Some('"'), '\\') => escaped = true,
            (Some('\''), '\'') if chars.peek() == Some(&'\'') => escaped = true,
            (Some(open), _) if c == open => {
                if c == end {
                    return Some(at);
                }
                quote = None;
            }
            (Some(_), _) => {}
            (None, '#') if last.is_whitespace() => comment = true,
            (None, '"' | '\'') if last.is_whitespace() || "[{,:".contains(last) => {
                quote = Some(c);
            }
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            (None, _) => {}
        }
    }
    None
}

/// A JSON file with its bytes as `taken`; none when it is not there or
/// empty, a note when it does not read.
pub fn json(path: &Path, notes: &mut Vec<String>, taken: Taken) -> Option<Value> {
    let text = match crate::shape::reading::bytes(path) {
        Ok(bytes) => taken(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => None,
    };
    let Some(text) = text else {
        notes.push(unread(path, "text"));
        return None;
    };
    if text.trim().is_empty() {
        return None;
    }
    let read = serde_json::from_str(&text);
    read.map_err(|e| notes.push(unread(path, &format!("JSON: {e}"))))
        .ok()
}

/// How `agy` takes the bytes of a file.
pub type Taken = fn(Vec<u8>) -> Option<String>;

/// Its settings and `config.json`: as UTF-8 and nothing else.
pub fn strict(bytes: Vec<u8>) -> Option<String> {
    String::from_utf8(bytes).ok()
}

/// Its files of hooks: whatever the bytes, and after a byte order mark.
pub fn marked(bytes: Vec<u8>) -> Option<String> {
    let text = String::from_utf8_lossy(&bytes);
    Some(text.trim_start_matches('\u{feff}').to_owned())
}

/// Those of servers and a plugin's manifest: with comments and a comma after
/// the last entry, too.
pub fn commented(bytes: Vec<u8>) -> Option<String> {
    marked(bytes).map(|text| plain(&text))
}

/// `text` with spaces for its comments and for a comma before a bracket
/// that closes, so that lines and columns stay.
fn plain(text: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut comma = None;
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('"', _) => {
                comma = None;
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            ('/', Some('/')) => {
                out.push(' ');
                while let Some(c) = chars.next_if(|c| *c != '\n') {
                    out.push(if c == '\r' { c } else { ' ' });
                }
            }
            ('/', Some('*')) => {
                chars.next();
                out.extend([' ', ' ']);
                let mut before = ' ';
                for c in chars.by_ref() {
                    out.push(if c == '\n' { c } else { ' ' });
                    if before == '*' && c == '/' {
                        break;
                    }
                    before = c;
                }
            }
            (',', _) => {
                comma = Some(out.len());
                out.push(c);
            }
            ('}' | ']', _) => {
                if let Some(at) = comma.take() {
                    out[at] = ' ';
                }
                out.push(c);
            }
            _ => {
                if !c.is_whitespace() {
                    comma = None;
                }
                out.push(c);
            }
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_last_commas_go_and_texts_stay() {
        let text = "// a\n{\"a\": [1, /* , */ 2,], \"b\": \"//,]\\\"\",}";
        let value: Value = serde_json::from_str(&plain(text)).unwrap();
        assert_eq!(value, serde_json::json!({"a": [1, 2], "b": "//,]\""}));
        assert_eq!(plain(text).len(), text.len());
    }

    /// Each was put in a skill and a rule and `agy` run with them.
    #[test]
    fn front_matter_reads_as_agy_reads_it() {
        let read = |text: &str, globs: &[&str]| {
            front(&format!("---\nx: y\n{text}\n---\nBody.\n"), globs).is_some()
        };
        for good in [
            "description: Use it when: a, b",
            "description: ab:",
            "description: it's \"a\" b #c",
            "description: \"a\n  b\" # c",
            "description:\n  a b",
            "description: >-\n  a: b",
            "description: a\n  b",
            "description: a\n\nmetadata:\n  a: b",
            "allowed-tools: Read, Bash(git:*)",
            "allowed-tools:\n- Read",
            "argument-hint: [a, \"]\"]",
            "# a\ndescription:\ta",
            "allowed-tools: [\n\"Read\", # ]\nit's\n]\nlicense: MIT",
            "metadata: {\"a\": [\n1\n], \"b\": {\n}\n} # c",
            "allowed-tools:\n  [\n\"a\"\n]",
            "license: 'one\ntwo'",
        ] {
            assert!(read(good, &[]) && read(good, &["globs"]), "{good}");
        }
        for bad in [
            "description: \"a\" b",
            "description: 'a",
            "description: [a]",
            "description: **a** b",
            "description: `a`",
            "description: - a",
            "description: > a",
            "description: a: b\n  c",
            "description: a\n  b: c",
            "description:\n  - a",
            "description: a\ndescription: b",
            "description:a",
            "name: a: b",
            "argument-hint: [a] [b]",
            "allowed-tools: [\n\"a\"\n] x",
            "allowed-tools: [\n\"a\"",
            "other: @a",
        ] {
            assert!(!read(bad, &[]) && !read(bad, &["globs"]), "{bad}");
        }
        assert!(read("globs: **/*.ts, *.js", &["globs"]) && !read("globs: *.ts", &[]));
        assert!(!read("globs: [\"*.ts\"]", &["globs"]) && read("globs: [\"*.ts\"]", &[]));
        for (text, said) in [
            ("a\n  b # c", "a b"),
            ("a#b\t# c", "a#b"),
            ("Use: a # b", "Use: a # b"),
            ("'it''s\n  so'", "it's so"),
            ("\"\\\"a\\\" \\u00e4\\\n  b\" # c", "\"a\" äb"),
            (">-\n  # a\n  b", "# a b"),
            ("~", ""),
            ("# c", ""),
        ] {
            let front = front(&format!("---\ndescription: {text}\n---\n"), &[]).unwrap();
            assert_eq!(front["description"], said, "{text}");
        }
        for (text, good) in [
            ("TRUE", true),
            ("'on'", true),
            ("n", true),
            ("", true),
            ("\"true\"", false),
            ("1", false),
        ] {
            assert_eq!(read(&format!("{ASKED}: {text}"), &[]), good, "{text}");
        }
        assert!(front("\u{feff}\n---\n---\nBody.\n", &[]).is_some());
        assert!(front("---\ndescription: a\n", &[]).is_none());
    }
}
