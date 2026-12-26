//! A page's front matter: one `name: value` a line between two `---` lines.
//! A value is a scalar, a list in brackets, or a list written one `- item`
//! a line.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::relation::Relation;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    One(String),
    Many(Vec<String>),
}

/// A page's text in its two parts, which together are the text.
pub struct Split<'a> {
    /// The front matter, its `---` lines included; empty where there is none.
    pub front: &'a str,
    pub body: &'a str,
    /// It opens and never closes, so all of it is body.
    pub is_open: bool,
}

pub fn split(text: &str) -> Split<'_> {
    let none = |is_open| Split {
        front: "",
        body: text,
        is_open,
    };
    let mut at = match text.starts_with('\u{feff}') {
        true => '\u{feff}'.len_utf8(),
        false => 0,
    };
    let mut lines = text[at..].split_inclusive('\n');
    match lines.next() {
        Some(line @ ("---\n" | "---\r\n")) => at += line.len(),
        _ => return none(false),
    }
    for line in lines {
        at += line.len();
        if matches!(line, "---" | "---\n" | "---\r\n") {
            let (front, body) = text.split_at(at);
            return Split {
                front,
                body,
                is_open: false,
            };
        }
    }
    none(true)
}

#[derive(Default)]
pub struct Fields {
    /// Each field once, in order; one written twice has its last value.
    fields: Vec<(String, Value)>,
    /// What in the block does not read.
    pub errors: Vec<String>,
}

impl Fields {
    pub fn read(split: &Split) -> Fields {
        static FIELD: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^([A-Za-z_][\w-]*):(?:\s+(.*))?$").unwrap());
        static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*-\s+(.*)$").unwrap());
        let mut read = Fields::default();
        if split.is_open {
            read.errors.push("frontmatter is not closed".into());
        }
        // Where each field is in the list.
        let mut places: HashMap<String, usize> = HashMap::new();
        // The field whose value was left out, so a list may follow.
        let mut open: Option<String> = None;
        let lines = split.front.lines();
        for line in lines.filter(|line| line.trim_start_matches('\u{feff}') != "---") {
            let said = line.trim();
            if said.is_empty() || said.starts_with('#') {
                continue;
            }
            if let (Some(name), Some(item)) = (&open, ITEM.captures(line)) {
                let (value, error) = scalar(item[1].trim());
                read.errors
                    .extend(error.map(|error| format!("{name}: {error}")));
                match places.get(name).map(|at| &mut read.fields[*at].1) {
                    Some(Value::Many(items)) => items.push(value),
                    Some(empty) => *empty = Value::Many(vec![value]),
                    None => {}
                }
                continue;
            }
            open = None;
            let Some(field) = FIELD.captures(line) else {
                let shown: String = said.chars().take(60).collect();
                read.errors
                    .push(format!("unreadable frontmatter line: {shown}"));
                continue;
            };
            let name = &field[1];
            let raw = field.get(2).map_or("", |value| value.as_str().trim());
            let (value, error) = value(raw);
            read.errors
                .extend(error.map(|error| format!("{name}: {error}")));
            if raw.is_empty() {
                open = Some(name.to_owned());
            }
            let is_once = name == "expires" || Relation::named(name).is_some();
            match places.get(name) {
                Some(at) => {
                    if is_once {
                        read.errors.push(format!("{name}: field is repeated"));
                    }
                    read.fields[*at].1 = value;
                }
                None => {
                    places.insert(name.to_owned(), read.fields.len());
                    read.fields.push((name.to_owned(), value));
                }
            }
        }
        read
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        (self.fields.iter()).map(|(name, value)| (name.as_str(), value))
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        (self.iter()).find_map(|(known, value)| (known == name).then_some(value))
    }

    /// The one value of `name`; empty where there is none. A list there is
    /// an error.
    pub fn one(&mut self, name: &str) -> String {
        match self.get(name) {
            Some(Value::One(value)) => value.clone(),
            Some(Value::Many(_)) => {
                self.errors
                    .push(format!("{name}: holds one value, not a list"));
                String::new()
            }
            None => String::new(),
        }
    }

    /// The values of `name`; a scalar is a list of one.
    pub fn many(&self, name: &str) -> Vec<String> {
        match self.get(name) {
            Some(Value::Many(values)) => values.clone(),
            Some(Value::One(value)) if !value.is_empty() => vec![value.clone()],
            _ => Vec::new(),
        }
    }
}

/// A field's value as written, and what is wrong with it.
fn value(raw: &str) -> (Value, Option<&'static str>) {
    let Some(inner) = raw
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        let (one, error) = scalar(raw);
        return (Value::One(one), error);
    };
    let items = match serde_json::from_str::<Vec<serde_json::Value>>(raw) {
        Ok(items) => (items.into_iter())
            .map(|item| match item {
                serde_json::Value::String(text) => text,
                other => other.to_string(),
            })
            .collect(),
        Err(_) => (inner.split(','))
            .map(|item| unquoted(item.trim()).to_owned())
            .filter(|item| !item.is_empty())
            .collect(),
    };
    (Value::Many(items), None)
}

fn scalar(raw: &str) -> (String, Option<&'static str>) {
    if raw.starts_with('"') {
        return match serde_json::from_str(raw) {
            Ok(value) => (value, None),
            Err(_) => (
                unquoted(raw).to_owned(),
                Some("unterminated or invalid double-quoted value"),
            ),
        };
    }
    if let Some(inner) = quoted(raw, '\'') {
        return (inner.replace("''", "'"), None);
    }
    static LOOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":\s|\s#").unwrap());
    let error = LOOSE
        .is_match(raw)
        .then_some("unquoted value contains \": \" or \" #\"; quote it");
    (raw.to_owned(), error)
}

/// Front matter that holds `fields`, but for those with no value.
pub fn written(fields: &[(&str, Value)]) -> String {
    let string = |value: &str| serde_json::Value::from(value).to_string();
    let mut text = "---\n".to_owned();
    for (name, value) in fields {
        let value = match value {
            Value::Many(items) if items.is_empty() => continue,
            Value::Many(items) => {
                let items: Vec<String> = items.iter().map(|item| string(item)).collect();
                format!("[{}]", items.join(", "))
            }
            Value::One(value) => {
                let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
                let is_plain =
                    |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
                match value.bytes().all(is_plain) {
                    _ if value.is_empty() => continue,
                    true => value,
                    false => string(&value),
                }
            }
        };
        text.push_str(&format!("{name}: {value}\n"));
    }
    text + "---\n"
}

fn quoted(raw: &str, quote: char) -> Option<&str> {
    raw.strip_prefix(quote)?.strip_suffix(quote)
}

fn unquoted(raw: &str) -> &str {
    quoted(raw, '"').or(quoted(raw, '\'')).unwrap_or(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(front: &str) -> Fields {
        Fields::read(&split(&format!("---\n{front}\n---\nbody")))
    }

    #[test]
    fn what_is_written_reads_back() {
        let one = |value: &str| Value::One(value.into());
        let many =
            |items: &[&str]| Value::Many(items.iter().map(|item| item.to_string()).collect());
        let fields = [
            ("kind", one("note")),
            ("summary", one("A \"hull\": round\n  # and slow \\")),
            ("none", one("")),
            ("aliases", many(&["one, two", "[three]"])),
            ("empty", many(&[])),
            ("updated", one("2031-02-03")),
        ];
        let text = written(&fields);
        assert_eq!(text.lines().nth(1), Some("kind: note"));
        let read = Fields::read(&split(&text));
        assert_eq!(read.errors, Vec::<String>::new());
        let found: Vec<_> = read
            .iter()
            .map(|(name, value)| (name, value.clone()))
            .collect();
        assert_eq!(
            found,
            [
                ("kind", one("note")),
                ("summary", one("A \"hull\": round # and slow \\")),
                ("aliases", many(&["one, two", "[three]"])),
                ("updated", one("2031-02-03")),
            ]
        );
    }

    #[test]
    fn the_two_parts_are_the_whole_text() {
        for (text, front) in [
            ("---\nkind: note\n---\n# T\n", "---\nkind: note\n---\n"),
            (
                "---\r\nkind: note\r\n---\r\nT",
                "---\r\nkind: note\r\n---\r\n",
            ),
            (
                "\u{feff}---\nkind: note\n---",
                "\u{feff}---\nkind: note\n---",
            ),
            ("---\nkind: note\n", ""),
            ("--- \nkind: note\n---\n", ""),
            ("# T\n---\n", ""),
            ("", ""),
        ] {
            let split = split(text);
            assert_eq!(split.front, front, "{text:?}");
            assert_eq!(format!("{}{}", split.front, split.body), text);
        }
        assert!(split("---\nkind: note\n").is_open);
        assert_eq!(
            Fields::read(&split("\u{feff}---\r\nkind: note\r\n---\r\n")).many("kind"),
            ["note"]
        );
    }

    #[test]
    fn values_read_as_they_are_written() {
        let mut fields = read(
            "summary: \"Bars: \\\"taste\\\" [always]\"\naliases: [\"a, b\", c]\nfacets: [x, 'y']\n\
             said: 'it''s'\nempty:\nplain: two words\ntags:\n  - one\n  - \"two: three\"\ncount: 3",
        );
        assert!(fields.errors.is_empty(), "{:?}", fields.errors);
        assert_eq!(fields.one("summary"), "Bars: \"taste\" [always]");
        // Not JSON, so commas part it.
        assert_eq!(fields.many("aliases"), ["\"a", "b\"", "c"]);
        assert_eq!(fields.many("facets"), ["x", "y"]);
        assert_eq!(fields.one("said"), "it's");
        assert!(fields.many("empty").is_empty());
        assert_eq!(fields.many("plain"), ["two words"]);
        assert_eq!(fields.many("tags"), ["one", "two: three"]);
        assert_eq!(read("a: [\"a, b\", \"c\"]").many("a"), ["a, b", "c"]);
    }

    #[test]
    fn what_does_not_read_is_named() {
        for (front, said) in [
            ("summary: a: b", "summary: unquoted value"),
            ("summary: \"a", "summary: unterminated"),
            ("  nested: x", "unreadable frontmatter line: nested: x"),
            (
                "expires: 2030-01-01\nexpires: 2030-01-02",
                "expires: field is repeated",
            ),
        ] {
            let errors = read(front).errors;
            assert!(
                errors.len() == 1 && errors[0].starts_with(said),
                "{errors:?}"
            );
        }
        let mut list = read("kind: [a, b]");
        assert_eq!(list.one("kind"), "");
        assert_eq!(list.errors, ["kind: holds one value, not a list"]);
    }
}
