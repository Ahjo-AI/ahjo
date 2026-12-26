//! The front matter of a skill or a rule where the program reads it as YAML and
//! leaves out what is none: `agy` 1.6.3, by the library of Go, Pi 1.10.0, by
//! that of JavaScript, and Codex 0.179.0, by one of Rust. A YAML parser reads
//! it here, event by event, so that nothing a file repeats or nests takes more
//! memory than its text. Every case in the tests was given to the program.
//!
//! The differences known, none of them in 154 real skill files. `agy` alone
//! takes quoted text or a list that goes on at the start of a line, tabs that
//! indent a table in brackets, `[-, a]`, and `\'` in double quotes; it refuses
//! `\/` in them and a front matter whose keys are all indented. Pi refuses a
//! tab before the first key, and takes `\ud83d\ude00` in quotes. Both refuse a
//! bracket that closes after plain text ending in a quote or a bracket, and
//! both take a space before the comma after quoted text. Spaces that follow
//! one another in a name are shown as one.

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
    /// A skill of Codex: what does not read as it stands is read again with
    /// quotes round each line's text that has a colon or an odd first letter.
    CodexSkill,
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
    let own;
    let lines = match of {
        Of::PiSkill => {
            own = text.replace("\r\n", "\n").replace('\r', "\n");
            pi_lines(&own)
        }
        _ => lines(text, of),
    };
    let lines = lines.ok_or(Unread::Refused)?;
    if lines.iter().map(|line| line.len() + 1).sum::<usize>() > MOST {
        return Err(Unread::Long);
    }
    let again = || match of {
        Of::CodexSkill => {
            let lines: Vec<String> = lines.iter().map(|line| requoted(line)).collect();
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            said(&lines, of)
        }
        _ => None,
    };
    said(&lines, of).or_else(again).ok_or(Unread::Refused)
}

/// Whether a skill's `agents/openai.yaml` keeps it out of Codex's prompt
/// until it is asked for by name: `allow_implicit_invocation: false` under
/// `policy`. Codex 0.179.0 passes over a whole file in which something it
/// knows has the wrong shape, and the skill is in the prompt. A text that
/// another part of the file stands in for (`*name`) is not looked up here.
pub fn codex_waits(text: &str) -> bool {
    const FLAG: &str = "policy.allow_implicit_invocation";
    const LISTS: &[&str] = &["policy.products", "dependencies.tools"];
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.len() > MOST {
        return false;
    }
    // What is open around an event: the key whose value comes next in a
    // table, or none in a list.
    let mut open: Vec<Option<String>> = vec![];
    let (mut known, mut documents, mut waits) = (BTreeSet::new(), 0, false);
    for event in Parser::new_from_str(text) {
        let Ok((event, _)) = event else {
            return false;
        };
        let said = match &event {
            Event::Scalar(text, style, ..) => (*style == ScalarStyle::Plain).then(|| &**text),
            Event::SequenceStart(..) | Event::MappingStart(..) | Event::Alias(..) => None,
            Event::SequenceEnd | Event::MappingEnd => {
                open.pop();
                if let Some(Some(key)) = open.last_mut() {
                    key.clear();
                }
                continue;
            }
            Event::DocumentStart(..) => {
                documents += 1;
                continue;
            }
            _ => continue,
        };
        let table = matches!(event, Event::MappingStart(..));
        let list = matches!(event, Event::SequenceStart(..));
        let null = said.is_some_and(|text| ["", "~", "null", "Null", "NULL"].contains(&text));
        // Known things stand no more than two tables down.
        let path = match open.as_slice() {
            [Some(one)] => one.clone(),
            [Some(one), Some(two)] => format!("{one}.{two}"),
            _ => String::new(),
        };
        let fits = match (open.as_slice(), &*path) {
            ([], _) => table,
            ([Some(one), Some(two), None], _) if one == "dependencies" && two == "tools" => table,
            (_, "interface" | "dependencies" | "policy") => table || null,
            (_, FLAG) => {
                waits = said.is_some_and(|text| ["false", "False", "FALSE"].contains(&text));
                waits || null || said.is_some_and(|t| ["true", "True", "TRUE"].contains(&t))
            }
            (_, path) if LISTS.contains(&path) => list || null,
            _ => true,
        };
        // An empty key is one that comes next.
        let is_key = matches!(open.last(), Some(Some(key)) if key.is_empty());
        if is_key {
            let key = match &event {
                // None that Codex knows is empty or has a dot in it.
                Event::Scalar(text, ..) if text.is_empty() || text.contains('.') => "?".to_owned(),
                Event::Scalar(text, ..) => text.to_string(),
                // A list or a table as a key is nothing Codex knows.
                _ => return false,
            };
            let path = match open.as_slice() {
                [_] => key.clone(),
                [Some(one), _] => format!("{one}.{key}"),
                _ => String::new(),
            };
            let is_known = ["interface", "dependencies", "policy", FLAG].contains(&&*path)
                || LISTS.contains(&&*path);
            if is_known && !known.insert(path) {
                return false;
            }
            *open.last_mut().expect("a table is open") = Some(key);
        } else if !fits {
            return false;
        } else if let Some(Some(key)) = open.last_mut()
            && !(table || list)
        {
            key.clear();
        }
        if table {
            open.push(Some(String::new()));
        } else if list {
            open.push(None);
        }
    }
    waits && documents == 1
}

/// What Pi takes for the front matter: from the text's first dashes to the
/// next line that begins with some, whatever comes after either.
fn pi_lines(text: &str) -> Option<Vec<&str>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text.strip_prefix("---")?;
    let yaml = &rest[..rest.find("\n---")?];
    // It leaves out one letter after the dashes, a line break as a rule.
    let mut letters = yaml.chars();
    letters.next();
    let yaml = letters.as_str();
    Some(match yaml.len() > MOST {
        // Too long, which its first line alone says.
        true => vec![yaml],
        false => yaml.lines().collect(),
    })
}

/// The lines between the two of dashes; none when they are not there.
fn lines<'a>(text: &'a str, of: Of) -> Option<Vec<&'a str>> {
    let whole = text;
    let text = text.trim_start_matches('\u{feff}');
    let text = match of {
        Of::AgySkill | Of::AgyRule(_) => text.trim_start(),
        // It takes no byte order mark, and dashes that stand further in.
        Of::CodexSkill | Of::PiSkill => whole,
    };
    let dashes = |line: &str| match of {
        Of::CodexSkill => line.trim() == "---",
        _ => line.trim_end() == "---",
    };
    let mut lines = text.lines();
    if !dashes(lines.next()?) {
        return None;
    }
    // No line after the closing dashes, nor one after what is too long, is
    // kept: a file may be 16 MB of blank ones.
    let (mut out, mut size) = (vec![], 0);
    for line in lines {
        if dashes(line) {
            return Some(out);
        }
        if size <= MOST {
            size += line.len() + 1;
            out.push(line);
        }
    }
    None
}

/// What these lines say; none when the program cannot read them.
fn said(lines: &[&str], of: Of) -> Option<BTreeMap<String, String>> {
    let globs = match of {
        Of::AgyRule(globs) => globs,
        Of::AgySkill | Of::PiSkill | Of::CodexSkill => &[],
    };
    let mut out = BTreeMap::new();
    let repeats = match of {
        Of::PiSkill => Repeats::Nowhere,
        Of::AgySkill | Of::AgyRule(_) => Repeats::Within,
        Of::CodexSkill => Repeats::Unknown(&["name", "description", "metadata"]),
    };
    for (key, value) in fields(&written(lines, of, globs), repeats)? {
        let is_text = ["name", "description"].contains(&&*key) || globs.contains(&&*key);
        let said = match (of, &value) {
            // Pi takes another name for none, and gives the folder's.
            (Of::PiSkill, value) if key == "name" && !value.text().is_some_and(is_words) => {
                String::new()
            }
            (Of::PiSkill, Value::Text(value)) if is_text && !is_words(value) => String::new(),
            (_, Value::List | Value::Table) if is_text => return None,
            (Of::AgySkill | Of::CodexSkill, Value::List) if key == "metadata" => return None,
            (Of::AgySkill | Of::CodexSkill, Value::Text(value))
                if key == "metadata" && !value.text.is_empty() =>
            {
                return None;
            }
            (Of::AgySkill, value) if key == ASKED && !value.text().is_some_and(flag) => {
                return None;
            }
            (Of::PiSkill, Value::Text(value)) if key == ASKED => {
                let asked = value.plain && ["true", "True", "TRUE"].contains(&&*value.text);
                asked.to_string()
            }
            (_, Value::Text(value)) => value.text.clone(),
            (_, Value::List | Value::Table) => String::new(),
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
            Of::PiSkill | Of::CodexSkill => out.push_str(line),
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

/// This line as Codex reads it the second time.
fn requoted(line: &str) -> String {
    let Some((key, value)) = line.split_once(": ").or_else(|| line.split_once(":\t")) else {
        return line.to_owned();
    };
    let value = value.trim();
    let value = value.split(" #").next().unwrap_or(value).trim_end();
    let odd = value.contains(": ")
        || value.contains(":\t")
        || value.starts_with(['`', '@'])
        || value.starts_with(['[', '{']) && Parser::new_from_str(value).any(|event| event.is_err());
    if key.trim_start().starts_with('#') || value.starts_with(['"', '\'', '|', '>']) || !odd {
        return line.to_owned();
    }
    format!("{key}: '{}'", value.replace('\'', "''"))
}

/// A text in the front matter, on one line.
struct Text {
    text: String,
    /// Not in quotes, nor a block of its own.
    plain: bool,
}

/// What stands behind a key.
enum Value {
    Text(Text),
    List,
    Table,
}

impl Value {
    fn text(&self) -> Option<&Text> {
        match self {
            Self::Text(text) => Some(text),
            Self::List | Self::Table => None,
        }
    }
}

/// Whether Pi has a text here, and not a number, a yes, a no or nothing.
fn is_words(value: &Text) -> bool {
    let text = value.text.as_str();
    let number = |text: &str| {
        let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
        let based = |start: &str, base: u32| {
            let rest = text.strip_prefix(start);
            rest.is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_digit(base)))
        };
        // `inf` and `nan` are words, and `f64` takes them.
        digits.starts_with(|c: char| c == '.' || c.is_ascii_digit()) && text.parse::<f64>().is_ok()
            || [".inf", ".Inf", ".INF"].contains(&digits)
            || [".nan", ".NaN", ".NAN"].contains(&text)
            || based("0x", 16)
            || based("0o", 8)
    };
    const FLAGS: &[&str] = &["true", "True", "TRUE", "false", "False", "FALSE"];
    !(value.plain && (text.is_empty() || FLAGS.contains(&text) || number(text)))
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

/// Where a key may stand in a table more than once.
#[derive(Clone, Copy)]
enum Repeats<'a> {
    Nowhere,
    /// In a table further down.
    Within,
    /// Anywhere, but for these at the top.
    Unknown(&'a [&'a str]),
}

/// The keys of the table that this YAML is, each with what stands behind it;
/// none when it is no YAML or no table.
fn fields(yaml: &str, repeats: Repeats) -> Option<Vec<(String, Value)>> {
    let mut open: Vec<Open> = vec![];
    let mut out = vec![];
    for event in Parser::new_from_str(yaml) {
        let (event, _) = event.ok()?;
        let value = match &event {
            Event::Scalar(text, style, ..) => {
                let plain = *style == ScalarStyle::Plain;
                let null = plain && ["~", "null", "Null", "NULL"].contains(&&**text);
                let words: Vec<&str> = text.split_whitespace().filter(|_| !null).collect();
                Value::Text(Text {
                    text: words.join(" "),
                    plain,
                })
            }
            Event::SequenceStart(..) => Value::List,
            Event::MappingStart(..) | Event::Alias(..) => Value::Table,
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
                Some(key) if top => out.push((key, value)),
                Some(_) => {}
                None => {
                    // A list or a table can be a key too, of no name here.
                    let key = match value {
                        Value::Text(key) => key.text,
                        Value::List | Value::Table => format!("?{}", keys.len()),
                    };
                    let once = match repeats {
                        Repeats::Nowhere => true,
                        Repeats::Within => top,
                        Repeats::Unknown(known) => top && known.contains(&&*key),
                    };
                    if !keys.insert(key.clone()) && once {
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

    /// Each was put beside a skill, and the skills in the prompt of Codex
    /// 0.179.0 looked at (`codex debug prompt-input`).
    #[test]
    fn codex_keeps_a_skill_out_of_its_prompt_as_its_settings_say() {
        const NO: &str = "policy:\n  allow_implicit_invocation: false\n";
        for waits in [
            NO,
            "policy:\n  allow_implicit_invocation: False\n",
            "policy:\n  allow_implicit_invocation: FALSE\n",
            "policy:\n  allow_implicit_invocation: !!bool false\n",
            "policy: {allow_implicit_invocation: false}\n",
            "policy:\r\n  allow_implicit_invocation: false\r\n",
            &format!("---\n{NO}"),
            &format!("{NO}...\n"),
            &format!("\u{feff}{NO}"),
            &format!("dependencies:\ninterface:\n{NO}"),
            &format!("dependencies:\n  tools:\n    - {{value: x}}\n{NO}"),
            &format!("interface:\n  display_name: 7\n{NO}"),
            &format!("what: [1]\n{NO}"),
            "policy:\n  other: 1\n  products: [codex]\n  allow_implicit_invocation: false\n",
        ] {
            assert!(codex_waits(waits), "{waits}");
        }
        for in_prompt in [
            "",
            "policy: 7\n",
            "policy:\n  allow_implicit_invocation: true\n",
            "policy:\n  allow_implicit_invocation: no\n",
            "policy:\n  allow_implicit_invocation: \"false\"\n",
            "policy:\n\tallow_implicit_invocation: false\n",
            "allow_implicit_invocation: false\n",
            "policy.allow_implicit_invocation: false\n",
            "policy:\n  allow_implicit_invocation: true\n  allow_implicit_invocation: false\n",
            &format!("{NO}{NO}"),
            &format!("{NO}---\na: 1\n"),
            &format!("{NO}  products: 7\n"),
            &format!("interface: [\n{NO}"),
            &format!("interface: 7\n{NO}"),
            &format!("dependencies: 7\n{NO}"),
            &format!("dependencies:\n  tools: 7\n{NO}"),
            &format!("dependencies:\n  tools:\n    - 7\n{NO}"),
        ] {
            assert!(!codex_waits(in_prompt), "{in_prompt}");
        }
        // What nests without end takes no more than its text.
        assert!(!codex_waits(&"[".repeat(MOST)));
    }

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
        for (text, good) in [
            ("x", false),
            ("\n  - a: b", false),
            ("", true),
            ("{}", true),
        ] {
            assert_eq!(read(&format!("metadata: {text}"), &[]), good, "{text}");
        }
    }

    /// Each was put in a skill and Codex 0.179.0 asked for its skills.
    #[test]
    fn front_matter_reads_as_codex_reads_it() {
        let read = |text: &str| {
            let skill = format!("---\nname: one\ndescription: {text}\n---\nBody.\n");
            let front = front(&skill, Of::CodexSkill).ok()?;
            Some(front["description"].clone())
        };
        for (good, said) in [
            ("Use when: a thing", "Use when: a thing"),
            ("Use this: and that:", "Use this: and that:"),
            ("a: b # c", "a: b"),
            ("a:\tb", "a: b"),
            ("[a] b", "[a] b"),
            ("[a: b", "[a: b"),
            ("[a, b] c: d", "[a, b] c: d"),
            ("{a} b", "{a} b"),
            ("{a: b}", "{a: b}"),
            ("`x` is it", "`x` is it"),
            ("@me does", "@me does"),
            ("- a: b", "- a: b"),
            ("*a: b", "*a: b"),
            ("%a: b", "%a: b"),
            ("a: 'b'", "a: 'b'"),
            (">\n  a\n  b", "a b"),
            ("true", "true"),
            ("123", "123"),
            ("null", ""),
            ("d\nother: [a] [b]", "d"),
            ("d\nmetadata:\n  a: b: c", "d"),
            ("d\nmetadata:\n  a: `b`", "d"),
            ("d\nmetadata:\n  a: 1\n  a: 2", "d"),
            ("d\nother: a\nother: b", "d"),
            ("d\n# c: d: e", "d"),
        ] {
            assert_eq!(read(good).as_deref(), Some(said), "{good}");
        }
        for bad in [
            "Use this:",
            "[a, b]",
            "[a]",
            "- a",
            "*a",
            "%a",
            "& b",
            "| b",
            "? b",
            ", b",
            "] b",
            "\"never ends",
            "\"a\" b",
            "'a' b: c",
            "\"a\": b",
            "\"a\\qb\"",
            "a: b\n  c",
            "a\n  b: c",
            "a\ndescription: b",
            "d\nmetadata: x",
            "d\nmetadata:\n  - a: b: c",
            "d\nmetadata:\n  a: b:",
            "d\nmetadata:\n\ta: b",
            "d\nother: \"a\" b",
            "d\nother: a:",
            "d\npaths:\n  - **/*.ts",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
        let whole = |text: &str| front(text, Of::CodexSkill).is_ok();
        assert!(whole(" ---\ndescription: d\n  ---\n") && whole("--- \r\na: b\r\n---\r\n"));
        for bad in [
            "\u{feff}---\na: b\n---\n",
            "\n---\na: b\n---\n",
            "---\na: b\n",
            "----\na: b\n---\n",
        ] {
            assert!(!whole(bad), "{bad:?}");
        }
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
            ("123", ""),
            ("-1.5e3", ""),
            ("0x1F", ""),
            ("True", ""),
            ("\"123\"", "123"),
            ("1.2.3", "1.2.3"),
            ("yes", "yes"),
            ("infinity", "infinity"),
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
        for (text, said) in [
            ("one", "one"),
            ("123", ""),
            ("true", ""),
            ("[a]", ""),
            ("'1'", "1"),
        ] {
            let skill = format!("---\nname: {text}\ndescription: d\n---\n");
            assert_eq!(front(&skill, Of::PiSkill).unwrap()["name"], said, "{text}");
        }
        for good in [
            "---\ra: b\r---\r",
            "----\na: b\n----\n",
            "---\na: b\n---Body",
            "\u{feff}---\na: b\n---\n",
        ] {
            assert_eq!(front(good, Of::PiSkill).unwrap()["a"], "b", "{good:?}");
        }
        for bad in [
            "\u{feff}\u{feff}---\na: b\n---\n",
            " ---\na: b\n---\n",
            "---\na: b\n ---\n",
        ] {
            assert!(front(bad, Of::PiSkill).is_err(), "{bad:?}");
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
