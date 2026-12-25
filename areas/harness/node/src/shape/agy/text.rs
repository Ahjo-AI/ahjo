//! How `agy` 1.6.3 takes the text of a JSON file, as each kind of its files
//! allows.

use super::super::unread;
use serde_json::Value;
use std::path::Path;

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
    marked(bytes).and_then(|text| plain(&text))
}

/// `text` with spaces for its comments and for a comma before a bracket
/// that closes, so that lines and columns stay. None when a comment does not
/// end: `agy` refuses the file, also for a `//` on a last line without a break.
fn plain(text: &str) -> Option<String> {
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
                chars.peek()?;
            }
            ('/', Some('*')) => {
                chars.next();
                out.extend([' ', ' ']);
                let mut before = ' ';
                loop {
                    let c = chars.next()?;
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
    Some(out.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_last_commas_go_and_texts_stay() {
        let text = "// a\n{\"a\": [1, /* , */ 2,], \"b\": \"//,]\\\"\",}";
        let value: Value = serde_json::from_str(&plain(text).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!({"a": [1, 2], "b": "//,]\""}));
        assert_eq!(plain(text).unwrap().len(), text.len());
    }

    #[test]
    fn a_comment_that_does_not_end_makes_the_file_unreadable() {
        for bad in ["{} // a", "{} // a\r", "{} /* a", "{} /*/"] {
            assert_eq!(plain(bad), None, "{bad:?}");
        }
        assert!(plain("{} // a\n").is_some() && plain("{} /* a */").is_some());
    }
}
