//! The node's real list of areas holds together: no two share a name, a
//! frame kind or a command, none takes a reserved kind or one of the
//! binary's own verbs, `ahjo kinds` prints who owns which kinds, `ahjo help
//! --all` lists every command, the shipped skill's examples are command
//! lines the CLI takes, and no word the glossaries avoid is in
//! what people and agents read (`words`). A scratch node supplies the
//! schemas, the help and the tools' descriptions.

use std::collections::BTreeMap;
#[cfg(unix)]
use std::net::SocketAddr;
use std::process::Command;

#[cfg(unix)]
use ahjo_testkit::{process::Node, tmux::Server};
#[cfg(unix)]
use serde_json::{Value, json};
#[cfg(unix)]
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ahjo_node_kit::listing;

mod words;

#[test]
fn the_listed_areas_do_not_conflict() {
    listing::check(ahjo::AREAS).unwrap();
    ahjo_node_kit::mcp::check(ahjo::TOOL_SETS, ahjo::AREAS).unwrap();
    for area in ahjo::AREAS {
        for command in area.commands {
            let noun = command.split('_').next().unwrap();
            assert!(
                !ahjo::VERBS.contains(&noun),
                "{}'s command {command} takes the binary's verb {noun}",
                area.name
            );
            let as_said = command.replacen('_', " ", 1);
            assert!(
                !ahjo::HOST_VERBS.contains(&as_said.as_str()) && as_said != "host gate",
                "{}'s command {command} is the binary's own verb",
                area.name
            );
        }
    }
}

#[test]
fn ahjo_kinds_prints_the_table_of_the_listed_areas() {
    let out = Command::new(env!("CARGO_BIN_EXE_ahjo"))
        .arg("kinds")
        .output()
        .unwrap();
    assert!(out.status.success());
    let printed = String::from_utf8(out.stdout).unwrap();
    assert_eq!(printed, listing::kinds_table(ahjo::AREAS));
    for area in ahjo::AREAS.iter().filter(|a| !a.kinds.is_empty()) {
        assert!(
            printed
                .lines()
                .any(|l| l.ends_with(&format!("  {}", area.name))),
            "{} has no row in\n{printed}",
            area.name
        );
    }
    assert!(printed.contains("the node's hello"), "{printed}");
}

/// An agent learns Ahjo's commands from `ahjo help --all`, which the `ahjo`
/// skill points to: a command it does not list is one no agent will find.
#[cfg(unix)]
#[test]
fn ahjo_help_all_lists_every_command_and_the_skill_points_there() {
    let Some((tmux, node)) = fresh_node("ahjo-help-all") else {
        return;
    };
    let out = ahjo(
        &tmux,
        &["help", "--all", "--node", &node.address.to_string()],
    );
    assert!(out.status.success(), "{out:?}");
    let listed = String::from_utf8(out.stdout).unwrap();
    let commands = ahjo::AREAS
        .iter()
        .flat_map(|area| area.commands.iter())
        .chain(ahjo_node_kit::own::COMMANDS);
    let unlisted: Vec<String> = commands
        .map(|command| {
            let (noun, verb) = command.split_once('_').unwrap();
            format!("ahjo {noun} {}", verb.replace('_', "-"))
        })
        .filter(|command| {
            !listed
                .lines()
                .any(|l| l.trim_start().starts_with(&format!("{command} ")))
        })
        .collect();
    assert!(
        unlisted.is_empty(),
        "ahjo help --all lists no {}:\n{listed}",
        unlisted.join(", ")
    );
    let skill = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/ahjo/SKILL.md");
    assert!(
        std::fs::read_to_string(skill)
            .unwrap()
            .contains("`ahjo help --all`"),
        "skills/ahjo/SKILL.md does not send agents to `ahjo help --all`"
    );
}

/// `ahjo` run as a test's own user, against a node of the test's own.
#[cfg(unix)]
fn ahjo(tmux: &Server, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ahjo"))
        .args(args)
        .env("HOME", tmux.dir())
        .env("XDG_CONFIG_HOME", tmux.dir().join("xdg"))
        .output()
        .unwrap()
}

/// What a skill's examples are checked against: the node's tools, and the
/// flags each of the binary's own verbs says it takes in its `--help`.
#[cfg(unix)]
struct Commands {
    tools: Vec<Value>,
    own: BTreeMap<String, Vec<String>>,
}

#[cfg(unix)]
async fn commands(tmux: &Server, node: &Node) -> Commands {
    let tools = rpc(node.address, "/mcp", "tools/list").await["tools"]
        .as_array()
        .unwrap()
        .clone();
    let mut own = BTreeMap::new();
    let below_a_noun = match cfg!(target_os = "linux") {
        true => ahjo::HOST_VERBS,
        false => &[],
    };
    for verb in ahjo::VERBS.iter().chain(below_a_noun) {
        let words: Vec<&str> = verb.split(' ').chain(["--help"]).collect();
        let out = ahjo(tmux, &words);
        assert!(out.status.success(), "ahjo {verb} --help: {out:?}");
        let help = String::from_utf8(out.stdout).unwrap();
        let mut flags: Vec<String> = help
            .split(|c: char| c.is_whitespace() || "[]|,".contains(c))
            .filter(|w| w.starts_with('-') && w.len() > 1)
            .map(|w| {
                w.split('=')
                    .next()
                    .unwrap()
                    .trim_end_matches(['.', ':', ')'])
                    .to_owned()
            })
            .collect();
        flags.extend(["--help".to_owned(), "-h".to_owned()]);
        own.insert(verb.to_string(), flags);
    }
    Commands { tools, own }
}

/// One example as written: the command's words, and whether it is a whole
/// command line (else a name such as `ahjo run show`, or a fragment such as
/// `run show --seats` that leaves the rest to its sentence).
#[cfg(unix)]
#[derive(Debug)]
struct Example {
    words: Vec<String>,
    whole: bool,
}

/// Why `example` is not a command line `ahjo` takes, if it is not; else
/// whether it was checked against a command at all (not a placeholder or a
/// span that names none). A placeholder (`<id>`, `$X`, `…`) stands for a
/// value of its flag's type.
#[cfg(unix)]
fn check(example: &Example, commands: &Commands) -> Result<bool, String> {
    let words = example
        .words
        .strip_prefix(&["ahjo".to_owned()][..])
        .unwrap_or(&example.words);
    let Some(first) = words.first() else {
        return Ok(false);
    };
    if placeholder(first) {
        return Ok(false);
    }
    let two = words.get(1).map(|verb| format!("{first} {verb}"));
    let own = [Some(first.clone()), two].into_iter().flatten();
    if let Some((first, flags)) = own
        .filter_map(|verb| commands.own.get_key_value(&verb))
        .next()
    {
        for word in &words[1..] {
            if word == "--" {
                break;
            }
            let flag = word.split('=').next().unwrap();
            if word.starts_with('-') && word.len() > 1 && !flags.iter().any(|f| f == flag) {
                return Err(format!("ahjo {first} takes no {flag}"));
            }
        }
        return Ok(true);
    }
    if !commands.tools.iter().any(|t| {
        t["name"]
            .as_str()
            .unwrap()
            .strip_prefix(first.as_str())
            .is_some_and(|v| v.starts_with('_'))
    }) {
        return match example.words[0] == "ahjo" {
            true => Err(format!("no noun or verb {first}")),
            false => Ok(false),
        };
    }
    let Some(verb) = words.get(1) else {
        return Ok(false);
    };
    if placeholder(verb) {
        return Ok(false);
    }
    // The tool the verb names, for its flags' types.
    let tool = commands
        .tools
        .iter()
        .find(|t| t["name"] == format!("{first}_{}", verb.replace('-', "_")));
    let properties = tool
        .map(|t| t["inputSchema"]["properties"].clone())
        .unwrap_or(Value::Null);
    let mut args: Vec<String> = Vec::new();
    let mut options = true;
    for (i, word) in words[1..].iter().enumerate() {
        if word == "--" {
            options = false;
        }
        let previous = (i > 0).then(|| words[i].as_str());
        let flag_of = |w: &str| w.strip_prefix("--").map(|f| f.replace('-', "_"));
        let short = options
            && word.len() > 1
            && word.starts_with('-')
            && !word.starts_with("--")
            && word != "-h"
            && word[1..].starts_with(|c: char| c.is_ascii_alphabetic())
            && !previous
                .and_then(flag_of)
                .is_some_and(|f| properties[&f].is_object());
        if short {
            return Err(format!("ahjo takes no short flag {word} but -h"));
        }
        let (inline, value) = match word.split_once('=') {
            Some((flag, value)) if word.starts_with("--") => (Some(flag), value),
            _ => (None, word.as_str()),
        };
        if !placeholder(value) {
            args.push(word.clone());
            continue;
        }
        let flag = inline.or(previous).and_then(flag_of);
        let kind = flag
            .map(|f| properties[&f]["type"].clone())
            .unwrap_or(Value::Null);
        let kind = match &kind {
            Value::Array(kinds) => kinds
                .iter()
                .find(|k| *k != "null")
                .cloned()
                .unwrap_or(Value::Null),
            kind => kind.clone(),
        };
        let stand_in = match kind.as_str() {
            Some("integer" | "number") => "1",
            Some("boolean") => "true",
            Some("object") => "{}",
            _ => value,
        };
        args.push(match inline {
            Some(flag) => format!("{flag}={stand_in}"),
            None => stand_in.to_owned(),
        });
    }
    let bare_name = example.words[0] == "ahjo" && words.len() == 2 && !example.whole;
    match ahjo_node_kit::cli::reading(first, &args, &commands.tools) {
        Ok((name, arguments)) => {
            let tool = commands
                .tools
                .iter()
                .find(|t| t["name"] == name.as_str())
                .unwrap();
            for (key, value) in arguments.as_object().into_iter().flatten() {
                let spec = &tool["inputSchema"]["properties"][key];
                let allowed = spec["enum"].as_array().or(spec["items"]["enum"].as_array());
                let values = value
                    .as_array()
                    .cloned()
                    .unwrap_or_else(|| vec![value.clone()]);
                for value in values
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|v| !placeholder(v))
                {
                    if allowed.is_some_and(|allowed| !allowed.iter().any(|a| a == value)) {
                        return Err(format!(
                            "--{} is one of {}, not {value}",
                            key.replace('_', "-"),
                            Value::from(allowed.unwrap().clone())
                        ));
                    }
                }
            }
            Ok(true)
        }
        Err(error) => {
            // The reason, without the usage the CLI adds below it.
            let error = format!("{error:#}");
            let error = error.lines().next().unwrap_or("").to_owned();
            // A name leaves out its arguments, and a fragment of a
            // sentence may name a flag without its value.
            let fragment = example.words[0] != "ahjo";
            let unfinished = error.starts_with("missing <") && (bare_name || fragment)
                || error.ends_with("needs a value") && fragment;
            match unfinished {
                true => Ok(true),
                false => Err(error),
            }
        }
    }
}

/// A word that stands for a value: `<id>`, `$ID`, `$(…)`, `…`.
#[cfg(unix)]
fn placeholder(word: &str) -> bool {
    word.contains(['<', '$', '…']) || word.contains("...")
}

/// The clean-machine check asks one thing of each noun and fails on one it
/// has no question for: said here, in the change that adds the noun, and
/// not first on a release already made.
#[test]
fn the_fresh_machine_check_asks_every_noun() {
    let guest =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/fresh-machine-guest");
    let guest = std::fs::read_to_string(guest).unwrap();
    let table = guest.split_once("local -A probes=(").unwrap().1;
    let table = table.split_once("\n\t)").unwrap().0;
    let asked: std::collections::BTreeSet<&str> = (table.lines())
        .filter_map(|line| line.trim().strip_prefix('[')?.split_once(']'))
        .map(|(noun, _)| noun)
        .collect();
    let nouns: std::collections::BTreeSet<&str> = ahjo::AREAS
        .iter()
        .flat_map(|area| area.commands.iter())
        .chain(ahjo_node_kit::own::COMMANDS)
        .map(|command| command.split_once('_').unwrap().0)
        .collect();
    assert_eq!(asked, nouns, "the probes in scripts/fresh-machine-guest");
}

/// Every example in `skills/ahjo` is a command line `ahjo` takes: its noun,
/// verb, flags, required arguments and chosen values are the node's, read
/// by the CLI's own reading of a command line (`cli::reading`). An example
/// is a command that starts with `ahjo` anywhere in a code block or span (also
/// after `$ `, `$(`, a pipe or `;`, across a `\` line end), or a span that
/// starts with a noun, as in `run show --seats`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_ahjo_skills_examples_name_real_commands_and_flags() {
    let Some((tmux, node)) = fresh_node("ahjo-examples") else {
        return;
    };
    let commands = commands(&tmux, &node).await;

    // Each way a wrong command line could be written down is caught.
    let wrong = "\
```sh\n$ ahjo session lsit\nx=$(ahjo session lsit --json)\nls | ahjo session lsit\ntrue; ahjo session lsit\nahjo session list \\\n  --bogus\n```\n\
~~~\nahjo session lsit\n~~~\n\
\n    ahjo session lsit\n\n\
Prose with `ahjo session\nlsit` wrapped, `ahjo session list -x`, `ahjo session send --text hi`, \
`ahjo session show <session> --wait soon`, `ahjo run wait <run> --until soon`, \
`ahjo help --bogus`.\n";
    let written = examples(wrong);
    let caught: Vec<String> = written
        .iter()
        .map(|e| check(e, &commands).err().unwrap_or_default())
        .collect();
    let lsit = "no command session lsit (did you mean ahjo session list?)";
    let expected = [
        lsit,
        lsit,
        lsit,
        lsit,
        "unknown flag --bogus",
        lsit,
        lsit,
        lsit,
        "ahjo takes no short flag -x",
        "missing <session>",
        "--wait is a whole number",
        "--until is one of",
        "ahjo help takes no --bogus",
    ];
    assert_eq!(caught.len(), expected.len(), "{written:?}\n{caught:#?}");
    for (why, expected) in caught.iter().zip(expected) {
        assert!(
            why.starts_with(expected),
            "expected {expected:?}, got {why:?}"
        );
    }
    for right in [
        "ahjo session list --json",
        "ahjo session show <session> --wait 60",
        "ahjo help --all",
    ] {
        let example = Example {
            words: shell_commands(right).remove(0),
            whole: true,
        };
        assert_eq!(check(&example, &commands), Ok(true), "{right}");
    }

    let skill = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/ahjo");
    let mut files = vec![skill.join("SKILL.md")];
    for file in std::fs::read_dir(skill.join("references")).unwrap() {
        files.push(file.unwrap().path());
    }
    let mut found = Vec::new();
    let mut checked = 0;
    for file in files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        for example in examples(&std::fs::read_to_string(&file).unwrap()) {
            match check(&example, &commands) {
                Ok(true) => checked += 1,
                Ok(false) => {}
                Err(why) => found.push(format!("{name}: `{}`: {why}", example.words.join(" "))),
            }
        }
    }
    assert!(
        checked > 50,
        "only {checked} examples checked against a command"
    );
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The examples in Markdown: each `ahjo` command in a fenced (``` or ~~~)
/// or indented code block, and in each code span, a span also when it
/// starts with a word that may be a noun.
#[cfg(unix)]
fn examples(text: &str) -> Vec<Example> {
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    let mut block = String::new();
    let mut paragraph = String::new();
    let mut lines = text.lines().peekable();
    let mut blank_before = true;
    let commands_of = |code: &str, out: &mut Vec<Example>| {
        for words in shell_commands(code) {
            if words.first().is_some_and(|w| w == "ahjo") {
                out.push(Example { words, whole: true });
            }
        }
    };
    let spans_of = |paragraph: &str, out: &mut Vec<Example>| {
        for span in paragraph.split('`').skip(1).step_by(2) {
            for words in shell_commands(span) {
                if words
                    .first()
                    .is_some_and(|w| w.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
                {
                    out.push(Example {
                        words,
                        whole: false,
                    });
                }
            }
        }
    };
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
                commands_of(&block.replace("\\\n", " "), &mut out);
                block.clear();
            } else {
                block.push_str(line);
                block.push('\n');
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            spans_of(&std::mem::take(&mut paragraph), &mut out);
            fence = Some(&trimmed[..3]);
            continue;
        }
        if (line.starts_with("    ") || line.starts_with('\t'))
            && (blank_before || paragraph.is_empty())
        {
            let mut code = format!("{trimmed}\n");
            while let Some(next) = lines.next_if(|l| l.starts_with("    ") || l.starts_with('\t')) {
                code.push_str(next.trim_start());
                code.push('\n');
            }
            commands_of(&code.replace("\\\n", " "), &mut out);
            blank_before = false;
            continue;
        }
        blank_before = trimmed.is_empty();
        if trimmed.is_empty() {
            spans_of(&std::mem::take(&mut paragraph), &mut out);
        } else {
            paragraph.push_str(line);
            paragraph.push(' ');
        }
    }
    spans_of(&paragraph, &mut out);
    out
}

/// The commands in shell `code`, each as its words: apart at a pipe, `;`,
/// `&&`, `||`, `&` or a line end, with a `$(…)` inside a word read as a
/// command of its own and a `$ ` prompt and redirections left out.
#[cfg(unix)]
fn shell_commands(code: &str) -> Vec<Vec<String>> {
    let mut done = Vec::new();
    // The commands being read, the innermost last, each with its words, the
    // word being read and whether a redirection has ended its words.
    let mut open: Vec<(Vec<String>, String, bool)> = vec![Default::default()];
    let mut quote: Option<char> = None;
    let mut chars = code.chars().peekable();
    let end_word = |command: &mut (Vec<String>, String, bool)| {
        let word = std::mem::take(&mut command.1);
        // A `$ ` before a command is its prompt.
        if !word.is_empty() && !command.2 && !(command.0.is_empty() && word == "$") {
            command.0.push(word);
        }
    };
    while let Some(c) = chars.next() {
        let nested = open.len() > 1;
        let top = open.last_mut().unwrap();
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => top.1.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, '$') if chars.peek() == Some(&'(') => {
                chars.next();
                top.1.push_str("$(…)");
                open.push(Default::default());
            }
            (None, ')') if nested => {
                let mut inner = open.pop().unwrap();
                end_word(&mut inner);
                done.push(inner.0);
            }
            (None, '|' | ';' | '&' | '\n') => {
                end_word(top);
                if !top.0.is_empty() {
                    done.push(std::mem::take(&mut top.0));
                }
                top.2 = false;
            }
            (None, '>') if top.1.is_empty() || top.1.chars().all(|c| c.is_ascii_digit()) => {
                top.1.clear();
                top.2 = true;
            }
            (None, c) if c.is_whitespace() => end_word(top),
            (None, c) => top.1.push(c),
        }
    }
    while let Some(mut command) = open.pop() {
        end_word(&mut command);
        if !command.0.is_empty() {
            done.push(command.0);
        }
    }
    done
}

// Shared verbs and the domain actions exposed by `ahjo help --all`.
const VERBS: &[&str] = &[
    "make",
    "list",
    "show",
    "read",
    "create",
    "edit",
    "delete",
    "abort",
    "apply",
    "approve",
    "arrange",
    // For command_change only (settled 2026-12-01, desk AH24): a command
    // that changes something says how, with one of the verbs here.
    "change",
    // An issue's holder: issue_claim takes it, issue_release gives it back.
    "claim",
    // Adds a comment to a Bead (issue_comment).
    "comment",
    "copy",
    "diff",
    // Ends the sessions started for an issue (issue_end_work).
    "end_work",
    "export",
    "land",
    "launch",
    "link",
    "move",
    "open",
    "pause",
    "pick",
    // Adds an entry to a saved agent's track record (agent_record).
    "record",
    "reject",
    "release",
    "reply",
    "resolve",
    "restart",
    "resume",
    "run",
    "search",
    "send",
    "start",
    "stop",
    "sync",
    "unlink",
    "validate",
    "wait",
    "write",
    "edit_hook",
    "create_hook",
    "delete_hook",
    "switch_hook",
    "edit_setting",
    "list_launch_flags",
    "list_folders",
    "list_windows",
    "send_keys",
    // One send of a scheduled prompt moved, the rest left (scheduled_move_send).
    "move_send",
    // What a node's area can do now (scheduled_list_capabilities).
    "list_capabilities",
    // The session one send went to (scheduled_show_session).
    "show_session",
    "edit_mouse",
    "mark_seen",
    "read_snapshot",
    "search_snapshot",
    "list_collections",
    "list_changes",
    "list_files",
    // The days a brain was worked on, and what left its inbox (brain_list_days,
    // brain_list_filed).
    "list_days",
    "list_filed",
    "read_texts",
    "list_collection",
    "search_paths",
    "create_folder",
    "list_recent",
    "list_images",
    "read_image",
    "stat",
    "show_transfer",
    "list_repositories",
    "list_archives",
    "list_examples",
    "list_history",
    "list_comments",
    "delete_archive",
    "show_shape",
    "show_quota",
];

#[test]
fn command_names_use_the_vocabulary_and_each_noun_has_one_owner() {
    let listings = ahjo::AREAS
        .iter()
        .map(|area| (area.name, area.commands))
        .chain([
            ("node", ahjo_node_kit::own::COMMANDS),
            ("tool set", ahjo_node_kit::mcp::SET_TOOLS),
        ]);
    let mut owners = BTreeMap::new();
    let mut found = Vec::new();
    for (area, commands) in listings {
        for &command in commands {
            let Some((noun, verb)) = command.split_once('_') else {
                found.push(format!("{area}: {command} is not noun_verb"));
                continue;
            };
            let relay = area == ahjo_relays::LISTING.name && retired_relay_word(command);
            if !snake_case(command) || retired_word(command) || relay || noun == "formation" {
                found.push(format!("{area}: {command} has an invalid command name"));
            }
            let area_verb =
                area == ahjo_relays::LISTING.name && ahjo_relays::COMMENT_VERBS.contains(&verb);
            if !VERBS.contains(&verb) && !area_verb {
                found.push(format!("{area}: {command} uses an unlisted verb {verb}"));
            }
            if let Some(owner) = owners.insert(noun, area)
                && owner != area
            {
                found.push(format!("{noun} is a noun in both {owner} and {area}"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

fn snake_case(name: &str) -> bool {
    name.starts_with(|ch: char| ch.is_ascii_lowercase())
        && name.split('_').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

fn retired_word(name: &str) -> bool {
    let retired = [
        "slot",
        "slots",
        "role",
        "roles",
        "character",
        "characters",
        "device",
        "devices",
        "board",
        "boards",
        "flow",
        "flows",
        "place",
        "places",
        "task",
        "tasks",
        "response",
        "responses",
        "persona",
        "personas",
        "human",
        "humans",
    ];
    name.split('_').any(|word| retired.contains(&word))
        || matches!(
            name,
            "work" | "work_item" | "work_items" | "session_stem" | "home"
        )
}

/// A relay's comments, annotations and replies were its notes, threads and
/// entries. Elsewhere a note stays a note (a harness's, a run's landing),
/// and a host has threads, so these are retired for the relay commands
/// alone.
fn retired_relay_word(name: &str) -> bool {
    let retired = ["note", "notes", "thread", "threads", "entry", "entries"];
    name.split('_').any(|word| retired.contains(&word))
}

/// A command of the relays area that is about relays themselves, not runs.
#[cfg(unix)]
fn relays_command(command: &str) -> bool {
    ahjo_relays::LISTING.commands.contains(&command) && !command.starts_with("run_")
}

/// Check declared fields even inside arrays, alternatives, maps and definitions.
#[cfg(unix)]
fn schema_names(at: &str, schema: &Value, relay: bool, found: &mut Vec<String>) {
    if let Some(fields) = schema.as_object() {
        for (key, value) in fields {
            match key.as_str() {
                "properties" | "patternProperties" | "$defs" | "definitions"
                | "dependentSchemas" => {
                    for (name, property) in value.as_object().into_iter().flatten() {
                        let path = format!("{at}.{name}");
                        if key == "properties"
                            && (!snake_case(name)
                                || retired_word(name)
                                || relay && retired_relay_word(name))
                        {
                            found.push(format!("{path} is not an allowed property name"));
                        }
                        schema_names(&path, property, relay, found);
                    }
                }
                "items"
                | "additionalItems"
                | "additionalProperties"
                | "contains"
                | "not"
                | "if"
                | "then"
                | "else"
                | "propertyNames"
                | "unevaluatedItems"
                | "unevaluatedProperties" => schema_names(at, value, relay, found),
                "anyOf" | "oneOf" | "allOf" | "prefixItems" => {
                    for branch in value.as_array().into_iter().flatten() {
                        schema_names(at, branch, relay, found);
                    }
                }
                _ => {}
            }
        }
    }
}

/// One JSON-RPC request to `path`: its result.
#[cfg(unix)]
async fn rpc(node: SocketAddr, path: &str, method: &str) -> Value {
    rpc_with(node, path, method, json!({})).await
}

/// [`rpc`] with `params`.
#[cfg(unix)]
async fn rpc_with(node: SocketAddr, path: &str, method: &str, params: Value) -> Value {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
    let mut stream = tokio::net::TcpStream::connect(node).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {node}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{path}: {response}");
    let answer: Value = serde_json::from_str(body).unwrap();
    answer["result"].clone()
}

/// What in a JSON schema no client can satisfy or read: an empty `enum`
/// takes no value, a `required` field no property describes, an array
/// without `items`, a type JSON Schema does not have.
#[cfg(unix)]
fn unsatisfiable(at: &str, schema: &Value, found: &mut Vec<String>) {
    const TYPES: &[&str] = &[
        "string", "integer", "number", "boolean", "object", "array", "null",
    ];
    let Some(fields) = schema.as_object() else {
        return found.push(format!("{at} is not a schema"));
    };
    if let Some(choices) = fields.get("enum")
        && choices.as_array().is_none_or(Vec::is_empty)
    {
        found.push(format!("{at} has an empty enum"));
    }
    let types: Vec<&str> = match fields.get("type") {
        Some(Value::String(one)) => vec![one],
        Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    for kind in &types {
        if !TYPES.contains(kind) {
            found.push(format!("{at} has the type {kind}"));
        }
    }
    if types.contains(&"array") {
        match fields.get("items") {
            Some(items) => unsatisfiable(&format!("{at}[]"), items, found),
            None => found.push(format!("{at} is an array without items")),
        }
    }
    let properties = fields.get("properties").and_then(Value::as_object);
    if let Some(properties) = properties {
        for (name, property) in properties {
            unsatisfiable(&format!("{at}.{name}"), property, found);
        }
    }
    for required in fields
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = required.as_str().unwrap_or_default();
        if !properties.is_some_and(|p| p.contains_key(name)) {
            found.push(format!("{at} requires {name}, which it does not describe"));
        }
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        for (i, branch) in fields
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            unsatisfiable(&format!("{at}.{key}[{i}]"), branch, found);
        }
    }
}

/// A node of the test's own with its own tmux server, no other users, no
/// folders and no relays; `None` where there is no tmux.
#[cfg(unix)]
fn fresh_node(label: &str) -> Option<(Server, Node)> {
    let tmux = Server::start_in(label)?;
    let config = tmux.dir().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[terminals]\nsocket = {:?}\n[files]\nroots = [{:?}]\n",
            tmux.socket_path(),
            tmux.dir()
        ),
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ahjo"));
    command
        .args(["serve", "--config"])
        .arg(&config)
        .env("HOME", tmux.dir())
        .env("XDG_CONFIG_HOME", tmux.dir().join("xdg"))
        .env("XDG_DATA_HOME", tmux.dir().join("data"))
        .env("XDG_STATE_HOME", tmux.dir().join("state"));
    let node = Node::start(&mut command, "127.0.0.1:0".parse().unwrap());
    Some((tmux, node))
}

/// What the CLI's help and every MCP tool say, their arguments' and answers'
/// descriptions, property names and enum values and each tool set's
/// instructions included, uses the glossary's words (`words`).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn help_and_tool_descriptions_say_the_glossary_words() {
    let Some((tmux, node)) = fresh_node("ahjo-words") else {
        return;
    };
    let mut check = words::Check::new();
    for args in [&["help"][..], &["help", "--all"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_ahjo"))
            .args(args)
            .arg("--node")
            .arg(node.address.to_string())
            .env("HOME", tmux.dir())
            .env("XDG_CONFIG_HOME", tmux.dir().join("xdg"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let help = String::from_utf8(out.stdout).unwrap();
        check.text(&format!("ahjo {}", args.join(" ")), 1, &help);
    }
    let mut seen = std::collections::BTreeSet::new();
    let paths = std::iter::once("/mcp".to_owned()).chain(
        ahjo::TOOL_SETS
            .iter()
            .map(|set| format!("/mcp/{}", set.name)),
    );
    for path in paths {
        let listed = rpc(node.address, &path, "tools/list").await;
        for tool in listed["tools"].as_array().unwrap() {
            let name = format!("{path} {}", tool["name"].as_str().unwrap());
            descriptions(&name, tool, &mut seen, &mut check);
        }
        let said = rpc(node.address, &path, "initialize").await;
        check.text(&path, 1, said["instructions"].as_str().unwrap_or_default());
    }
    assert!(
        seen.len() > 100,
        "too few descriptions read: {}",
        seen.len()
    );
    let found = check.finish(&["ahjo", "/mcp"]);
    assert!(
        found.is_empty(),
        "{} found:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// Checks each title, description, property name and enum value in `value`
/// once, wherever it stands.
#[cfg(unix)]
fn descriptions(
    at: &str,
    value: &Value,
    seen: &mut std::collections::BTreeSet<String>,
    check: &mut words::Check,
) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                match value.as_str() {
                    Some(text) if matches!(key.as_str(), "title" | "description" | "const") => {
                        if seen.insert(text.to_owned()) {
                            check.text(at, 1, text);
                        }
                    }
                    _ => {
                        // A property's name and an enum's values are what a
                        // client writes, read as their words (`edge_id` as
                        // "edge id"), each in backticks as a name in code is.
                        let names: Vec<&str> = match (key.as_str(), value) {
                            ("properties", Value::Object(properties)) => {
                                properties.keys().map(String::as_str).collect()
                            }
                            ("enum", Value::Array(items)) => {
                                items.iter().filter_map(Value::as_str).collect()
                            }
                            _ => Vec::new(),
                        };
                        for name in names {
                            if seen.insert(format!("name {name}")) {
                                // In backticks, as a name a client writes.
                                check.text(at, 1, &format!("`{name}`"));
                            }
                        }
                        descriptions(at, value, seen, check)
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                descriptions(at, item, seen, check);
            }
        }
        _ => {}
    }
}

/// Every tool the whole node serves, on `/mcp` and in each tool set, takes
/// arguments a client can give and says whether it changes anything. A
/// fresh node is the hard case: no other users, no folders, no relays.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn every_tool_has_a_satisfiable_schema_and_says_what_it_does() {
    let Some((_tmux, node)) = fresh_node("ahjo-schemas") else {
        return;
    };
    let mut found = Vec::new();
    let paths = std::iter::once("/mcp".to_owned()).chain(
        ahjo::TOOL_SETS
            .iter()
            .map(|set| format!("/mcp/{}", set.name)),
    );
    for path in paths {
        // Output schemas come only when asked for, as here, to read them.
        let unasked = rpc(node.address, &path, "tools/list").await;
        let outputs = unasked["tools"][0].get("outputSchema").is_some();
        assert!(!outputs, "{path}");
        let asked = json!({ "_meta": { "ahjo/outputs": true } });
        let listed = rpc_with(node.address, &path, "tools/list", asked).await;
        let tools = listed["tools"].as_array().unwrap();
        assert!(!tools.is_empty(), "{path}");
        for tool in tools {
            let command = tool["name"].as_str().unwrap();
            let name = format!("{path} {command}");
            let relay = relays_command(command);
            if !snake_case(command) || retired_word(command) || relay && retired_relay_word(command)
            {
                found.push(format!("{name} has an invalid command name"));
            }
            for key in ["inputSchema", "outputSchema"] {
                if let Some(schema) = tool.get(key).filter(|schema| schema.is_object()) {
                    schema_names(&format!("{name} {key}"), schema, relay, &mut found);
                } else {
                    found.push(format!("{name} has no {key}"));
                }
            }
            let schema = &tool["inputSchema"];
            if schema["type"] != "object" {
                found.push(format!("{name} takes no object"));
            }
            unsatisfiable(&name, schema, &mut found);
            if !tool["annotations"]["readOnlyHint"].is_boolean() {
                found.push(format!("{name} does not say whether it only reads"));
            }
            if !tool["title"].as_str().is_some_and(|t| !t.is_empty()) {
                found.push(format!("{name} has no title"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));

    // A set lists its tools in its order, and the part of its instructions
    // a client may show alone stands alone.
    for set in ahjo::TOOL_SETS {
        let path = format!("/mcp/{}", set.name);
        let listed = rpc(node.address, &path, "tools/list").await;
        let names: Vec<&str> = listed["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, set.tools, "{path}");
        let said = rpc(node.address, &path, "initialize").await;
        let first = said["instructions"]
            .as_str()
            .unwrap()
            .split("\n\n")
            .next()
            .unwrap();
        assert!(first.chars().count() <= 512, "{path}: {first}");
    }
}
