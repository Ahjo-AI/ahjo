//! The front matter of a skill or a rule where the program reads it as YAML and
//! leaves out what is none: `agy` 1.6.3, by the library of Go, and Pi 1.10.0,
//! by that of JavaScript. A YAML parser reads it here, event by event, so that
//! nothing a file repeats or nests takes more memory than its text. Every case
//! in the tests was given to the program; the difference known is quoted text
//! or a list that goes on at the start of a line, which `agy` alone takes.

use saphyr_parser::{Event, Parser, ScalarStyle};
use std::collections::{BTreeMap, BTreeSet};

/// The key of a skill that waits to be asked for.
pub const ASKED: &str = "disable-model-invocation";

/// Whose front matter it is: each program has ways of its own.
#[derive(Clone, Copy)]
pub enum Of<'a> {
    /// A skill of `agy`: a colon may stand in the one line of its
    /// description, and what asks for it has to be a yes or a no.
    AgySkill,
    /// A rule of `agy`: the same colon, and a glob under one of these keys
    /// may open with a star.
    AgyRule(&'a [&'a str]),
    /// A skill of Pi, which takes YAML alone, and `true` only without quotes.
    PiSkill,
}

/// Why a front matter says nothing here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unread {
    /// There is none, or the program cannot read it.
    Refused,
    /// It is over [`MOST`]. What the program does with it is not known.
    Long,
}

/// The most bytes of front matter that are taken apart here. The parser takes
/// up to 300 times as much memory, and a project's file is not the user's own.
const MOST: usize = 64 * 1024;

/// The reason on a skill or a rule whose front matter is over [`MOST`].
pub const LONG: &str = "this node cannot read it: its front matter is over 64 KB";

/// What the front matter says, each text on one line and a list or a table
/// as an empty one.
pub fn front(text: &str, of: Of) -> Result<BTreeMap<String, String>, Unread> {
    let lines = lines(text, of).ok_or(Unread::Refused)?;
    if lines.iter().map(|line| line.len() + 1).sum::<usize>() > MOST {
        return Err(Unread::Long);
    }
    said(&lines, of).ok_or(Unread::Refused)
}

/// The lines between the two of dashes; none when they are not there.
fn lines<'a>(text: &'a str, of: Of) -> Option<Vec<&'a str>> {
    let text = text.trim_start_matches('\u{feff}');
    let text = match of {
        Of::PiSkill => text,
        Of::AgySkill | Of::AgyRule(_) => text.trim_start(),
    };
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut lines: Vec<&str> = lines.collect();
    let end = lines.iter().position(|line| line.trim_end() == "---")?;
    lines.truncate(end);
    Some(lines)
}

/// What these lines say; none when the program cannot read them.
fn said(lines: &[&str], of: Of) -> Option<BTreeMap<String, String>> {
    let globs = match of {
        Of::AgyRule(globs) => globs,
        Of::AgySkill | Of::PiSkill => &[],
    };
    let mut out = BTreeMap::new();
    let repeats = !matches!(of, Of::PiSkill);
    for (key, value) in fields(&written(lines, of, globs), repeats)? {
        let is_text = ["name", "description"].contains(&&*key) || globs.contains(&&*key);
        let said = match (of, &value) {
            (_, None) if is_text => return None,
            (Of::AgySkill, value) if key == ASKED && !value.as_ref().is_some_and(flag) => {
                return None;
            }
            (Of::PiSkill, Some(value)) if key == ASKED => {
                let asked = value.plain && ["true", "True", "TRUE"].contains(&&*value.text);
                asked.to_string()
            }
            (_, Some(value)) => value.text.clone(),
            (_, None) => String::new(),
        };
        out.insert(key, said);
    }
    Some(out)
}

/// The lines as YAML has to have them: what the program lets pass is put in
/// quotes.
fn written(lines: &[&str], of: Of, globs: &[&str]) -> String {
    let mut out = String::new();
    let mut before = "";
    for line in lines {
        // The parser takes a bracket that closes no further out than its key
        // only after a text without quotes; the programs always do.
        let last = before.strip_suffix(',').unwrap_or(before);
        let ended = last.ends_with(['"', '\'', '[', ']', '{', '}'])
            || before.starts_with('#')
            || before.contains(" #");
        if ended && line.trim_start().starts_with([']', '}']) {
            out.push(' ');
        }
        match of {
            Of::PiSkill => out.push_str(line),
            Of::AgySkill | Of::AgyRule(_) => match quoted(line, globs) {
                Some(line) => out.push_str(&line),
                None => out.push_str(line),
            },
        }
        out.push('\n');
        if !line.trim().is_empty() {
            before = line.trim();
        }
    }
    out
}

/// This line in quotes when only `agy` can read it as it stands.
fn quoted(line: &str, globs: &[&str]) -> Option<String> {
    let (key, value) = line.split_once(": ").or_else(|| line.split_once(":\t"))?;
    let value = value.trim();
    let paired = |text: &str| text.contains(": ") || text.ends_with(':');
    let is_glob = globs.contains(&key.trim_end());
    let let_pass = if is_glob {
        !value.is_empty() && !value.starts_with(['[', '{', '"', '\'', '#']) && !paired(value)
    } else {
        let comment = value.find(" #").unwrap_or(value.len());
        key.trim_end() == "description"
            && paired(value[..comment].trim_end())
            && !value.starts_with(|c| "\"'[]{}|>@`%*,#".contains(c))
            && !value.starts_with("- ")
            && !value.starts_with("? ")
    };
    let_pass.then(|| format!("{key}: '{}'", value.replace('\'', "''")))
}

/// A text in the front matter, on one line.
struct Text {
    text: String,
    /// Not in quotes, nor a block of its own.
    plain: bool,
}

/// Whether `value` is a yes or a no to `agy`: in quotes `true` and `false`
/// are neither.
fn flag(value: &Text) -> bool {
    let said = value.text.to_lowercase();
    ["y", "yes", "on", "n", "no", "off"].contains(&&*said)
        || value.plain && ["", "true", "false"].contains(&&*said)
}

/// What stands open around an event.
enum Open {
    List,
    /// The keys it has, and the one whose value comes next.
    Table(BTreeSet<String>, Option<String>),
}

/// The keys of the table that this YAML is, each with its text, or none for
/// a list or a table; none when it is no YAML or no table. A key stands in a
/// table once, in one further down more often when it `repeats`.
fn fields(yaml: &str, repeats: bool) -> Option<Vec<(String, Option<Text>)>> {
    let mut open: Vec<Open> = vec![];
    let mut out = vec![];
    for event in Parser::new_from_str(yaml) {
        let (event, _) = event.ok()?;
        let text = match &event {
            Event::Scalar(text, style, ..) => {
                let plain = *style == ScalarStyle::Plain;
                let null = plain && ["~", "null", "Null", "NULL"].contains(&&**text);
                let words: Vec<&str> = text.split_whitespace().filter(|_| !null).collect();
                Some(Text {
                    text: words.join(" "),
                    plain,
                })
            }
            Event::SequenceStart(..) | Event::MappingStart(..) | Event::Alias(..) => None,
            Event::SequenceEnd | Event::MappingEnd => {
                open.pop();
                continue;
            }
            _ => continue,
        };
        let top = open.len() == 1;
        match open.last_mut() {
            None if !matches!(event, Event::MappingStart(..)) => return None,
            None | Some(Open::List) => {}
            Some(Open::Table(keys, next)) => match next.take() {
                Some(key) if top => out.push((key, text)),
                Some(_) => {}
                None => {
                    // A list or a table can be a key too, of no name here.
                    let key = text.map_or(format!("?{}", keys.len()), |key| key.text);
                    if !keys.insert(key.clone()) && (top || !repeats) {
                        return None;
                    }
                    *next = Some(key);
                }
            },
        }
        match event {
            Event::SequenceStart(..) => open.push(Open::List),
            Event::MappingStart(..) => open.push(Open::Table(BTreeSet::new(), None)),
            _ => {}
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each was put in a skill and a rule and `agy` run with them.
    #[test]
    fn front_matter_reads_as_agy_reads_it() {
        let read = |text: &str, globs: &[&str]| {
            let of = match globs {
                [] => Of::AgySkill,
                globs => Of::AgyRule(globs),
            };
            front(&format!("---\nx: y\n{text}\n---\nBody.\n"), of).is_ok()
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
            "allowed-tools: [\n  \"Read\", # ]\n  it's\n]\nlicense: MIT",
            "allowed-tools: [\n  \"Read\",\n  \"Write\"\n]\nlicense: MIT",
            "metadata: {\"a\": [\n 1\n ], \"b\": {\n }\n } # c",
            "allowed-tools:\n  [\n  \"a\"\n]",
            "license: 'one\n two'",
            "description:\n  \"Use it when: a\"",
            "metadata:\n  a: 1\n  a: 2",
            "metadata: {\n  \"a\": {\n    \"b\": \"x\"\n  }\n}",
            "metadata:\n  a: {\n    \"b\": \"x\"\n  }",
            "allowed-tools: [\n  \"Read\" # c\n\n  # d\n]",
            "allowed-tools: [\n]\nmetadata: {\n}",
            "allowed-tools: [\n  \"Read\",\n]",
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
            "metadata:\n  short: Use when: a",
            "paths:\n  - **/*.ts",
            "triggers:\n  - \"deploy\" or \"ship\"",
            "description: a\n]",
            "license: \"a\"\n}",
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
            let front = front(&format!("---\ndescription: {text}\n---\n"), Of::AgySkill).unwrap();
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
        assert!(front("\u{feff}\n---\n---\nBody.\n", Of::AgySkill).is_ok());
        assert!(front("---\ndescription: a\n", Of::AgySkill).is_err());
    }

    /// Each was given to the parser of Pi 1.10.0, whose skill it is only when
    /// that reads a description.
    #[test]
    fn front_matter_reads_as_pi_reads_it() {
        let read = |text: &str| {
            let skill = format!("---\nname: one\ndescription: {text}\n---\nBody.\n");
            let front = front(&skill, Of::PiSkill).ok()?;
            Some(front["description"].clone())
        };
        for (good, said) in [
            ("Use when:a thing", "Use when:a thing"),
            ("Use at 10:30", "Use at 10:30"),
            ("\"Use when: a\"", "Use when: a"),
            ("'it''s: ok'", "it's: ok"),
            ("a # comment: x", "a"),
            (">\n  Use when: folded", "Use when: folded"),
            ("plain\n  next line", "plain next line"),
            ("-dash", "-dash"),
            ("?ask", "?ask"),
            ("null", ""),
            (
                "\n  \"Use when: on the next line\"",
                "Use when: on the next line",
            ),
            ("Good.\ntools: [\n  \"a\",\n  \"b\"\n]", "Good."),
            ("Good.\nmetadata:\n  short: \"Use when: a\"", "Good."),
            (
                "Good.\nmetadata: {\n  \"a\": {\n    \"b\": \"x\"\n  }\n}",
                "Good.",
            ),
            ("Good.\nmetadata:\n  a: {\n    \"b\": \"x\"\n  }", "Good."),
            ("Good.\ntools: [\n  \"a\" # c\n\n  # d\n]", "Good."),
            ("Good.\ntools: [\n]\nmetadata: {\n}", "Good."),
            ("Good.\ntools: [\n  \"a\",\n]", "Good."),
            ("Good.\nallowed-tools: Read, Bash(git:*)", "Good."),
        ] {
            assert_eq!(read(good).as_deref(), Some(said), "{good}");
        }
        for bad in [
            "Use when: a thing",
            "ends with colon:",
            "a: b # c",
            "plain\n  Use when: next",
            "\"a\" and b",
            "\"open",
            "`code` first",
            "@x first",
            "%x first",
            "*star first",
            "[a, b]",
            "[a] b",
            "- a list",
            "? what",
            "> text",
            "\"a \\q b\"",
            "Good.\nmetadata:\n  short: Use when: a",
            "Good.\nmetadata:\n  a: 1\n  a: 2",
            "Good.\npaths:\n  - **/*.ts",
            "Good.\ntriggers:\n  - \"deploy\" or \"ship\"",
            "Good.\ndescription: Again.",
            "Good.\n]",
            "Good.\nlicense: \"a\"\n}",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
        for (text, asked) in [("true", "true"), ("True", "true"), ("\"true\"", "false")] {
            let skill = format!("---\n{ASKED}: {text}\n---\n");
            assert_eq!(front(&skill, Of::PiSkill).unwrap()[ASKED], asked, "{text}");
        }
    }

    /// A project's file is not the user's own: one made to be large when it is
    /// taken apart is read, or refused, as fast as any.
    #[test]
    fn a_file_made_to_grow_or_nest_without_end_is_read_in_little_time() {
        let started = std::time::Instant::now();
        let mut grows = String::from("a0: &a0 x\n");
        for n in 1..60 {
            let of = format!("*a{}", n - 1);
            grows += &format!("a{n}: &a{n} [{}]\n", [&*of; 9].join(", "));
        }
        for text in [
            grows,
            "[".repeat(1 << 20),
            format!("a:\n {}x", "- ".repeat(1 << 16)),
            format!("a: \"{}\"", "\\n".repeat(1 << 20)),
            "? ".repeat(1 << 23),
        ] {
            let _ = front(&format!("---\n{text}\n---\n"), Of::PiSkill);
        }
        let of = |long: usize| {
            let text = format!("---\n{}\n---\n", "#".repeat(long - 1));
            front(&text, Of::PiSkill).err()
        };
        assert_eq!((of(MOST), of(MOST + 1)), (None, Some(Unread::Long)));
        assert!(started.elapsed().as_secs() < 20);
    }
}
