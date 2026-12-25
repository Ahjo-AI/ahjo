//! What people and agents read says the glossary's words. A word listed under
//! _Avoid_ in `/srv/GLOSSARY.md` or Ahjo's `GLOSSARY.md` is an old or wrong
//! name, and it stays out of Ahjo's core docs, `docs/` (not the ADRs, which
//! record what was said), the two skills, the strings its apps show, the
//! strings its nodes, contracts and engine say (errors, answers, briefs), the
//! CLI's help and the MCP tools' descriptions, property names and enum values
//! (`areas.rs` reads those from a node of its own). Upgrade code, which must
//! name the old words, is in none of these.
//!
//! Most words are avoided outright. A word that also has a sense the glossary
//! keeps has a rule in `RULES` that says where it is still wrong; a new such
//! word in a glossary fails here until it has one. `ALLOWED` is the short list
//! of places where an avoided word is right, each with its reason.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// How a word with a sense the glossary keeps is checked.
enum Look {
    /// Avoided wherever it stands, except inside one of these phrases, which
    /// name the sense that stays.
    Except(&'static [&'static str]),
    /// Avoided only as one of these phrases, which name the sense that goes.
    /// Empty when the avoided sense has no wording of its own to find.
    Only(&'static [&'static str]),
}

struct Rule {
    word: &'static str,
    look: Look,
    why: &'static str,
}

const RULES: &[Rule] = &[
    Rule {
        word: "node",
        look: Look::Only(&[
            "node kind",
            "gate node",
            "step node",
            "input node",
            "end node",
            "limit node",
            "board node",
            "relay node",
            "relay's node",
        ]),
        why: "a node is one running Ahjo; a thing on a relay's board is a card",
    },
    Rule {
        word: "step",
        look: Look::Only(&["step gate", "gate kind step", "decided by a step"]),
        why: "a step is a piece of a relay's work; the gate kind a judge decides was step",
    },
    Rule {
        word: "type",
        look: Look::Only(&[
            "formation type",
            "step type",
            "type of step",
            "type of formation",
            "solo type",
            "peer type",
            "orchestrated type",
        ]),
        why: "a type stays what you type, a type size and a code type; how a step's seats work together is its formation",
    },
    Rule {
        word: "note",
        // Never looked for: the shared glossary accepts note for a comment,
        // and no phrase tells a comment from an annotation.
        look: Look::Only(&[]),
        why: "a note is also a comment, the brain's page of one finding, a user's note, a Desk mark and a Bead's notes; only an annotation is not called one",
    },
    Rule {
        word: "notes",
        look: Look::Only(&[
            "agent notes",
            "agent's notes",
            "notes on an agent",
            "notes of an agent",
        ]),
        why: "notes stay notes (a Bead's, the user's); how a saved agent has done is its track record",
    },
    Rule {
        word: "entry",
        look: Look::Only(&[
            "comment entry",
            "annotation entry",
            "thread entry",
            "entry in a comment",
            "entry in an annotation",
            "comment's entry",
        ]),
        why: "entries stay a track record's and a Start menu's; one thing said in a comment is a reply",
    },
    Rule {
        word: "response",
        look: Look::Only(&[
            "gate response",
            "your response",
            "user response",
            "user's response",
            "response to a gate",
            "response to the gate",
        ]),
        why: "a response stays what a request gets back; the words given when deciding are a reason",
    },
    Rule {
        word: "connection",
        look: Look::Only(&[
            "card connection",
            "board connection",
            "relay connection",
            "relay's connection",
            "connection between cards",
            "connection from a card",
        ]),
        why: "a connection stays a network's; a line on a relay's board is a wire",
    },
    Rule {
        word: "edge",
        look: Look::Only(&[
            "edge id",
            "routed edge",
            "layout edge",
            "relay edge",
            "relay's edge",
            "edge between cards",
            "edge from a card",
            "edge to a card",
            "new edge",
        ]),
        why: "an edge stays the side of a card, a window or a screen; a line on a relay's board is a wire",
    },
    Rule {
        word: "flow",
        look: Look::Only(&[
            "flows",
            "relay flow",
            "flow file",
            "new flow",
            "run a flow",
            "flow run",
            "flow's",
        ]),
        why: "a flow stays how work or layout moves; a relay is not a flow",
    },
    Rule {
        word: "workflow",
        look: Look::Only(&[
            "relay workflow",
            "workflow file",
            "workflow run",
            "new workflow",
            "run a workflow",
            "workflow step",
            "workflow's step",
            "workflow editor",
        ]),
        why: "a workflow stays any way work is organised, and a relay manages one; a relay is not called a workflow (AH34 Q5)",
    },
    Rule {
        word: "place",
        look: Look::Only(&[
            "machine place",
            "node's place",
            "place of a node",
            "device's place",
        ]),
        why: "a place stays where something stands; the operating system Ahjo runs in is an environment",
    },
    Rule {
        word: "home",
        look: Look::Only(&[
            "each home",
            "every home",
            "machine home",
            "home it runs",
            "node's home environment",
        ]),
        why: "home stays the home folder, `HOME` and the Home key; the operating system Ahjo runs in is an environment",
    },
    Rule {
        word: "thread",
        look: Look::Except(&[
            "ui thread",
            "network thread",
            "video thread",
            "panic on thread",
            "# threads",
            "`threads`",
            "walk thread",
            "proc thread",
            "thread-hours",
        ]),
        why: "a thread of a process stays a thread, named as one (a host's `threads`, Windows' Proc Thread Attribute); a project, a conversation and a comment are not",
    },
    Rule {
        word: "task",
        look: Look::Except(&["task scheduler", "`task`"]),
        why: "Windows' Task Scheduler and Beads' issue type `task` are their own words",
    },
    Rule {
        word: "profile",
        look: Look::Only(&[
            "agent profile",
            "agent's profile",
            "saved profile",
            "harness profile",
            "profile of an agent",
        ]),
        why: "a code check's profile and a tunnel's are theirs; a kept agent setup is a saved agent",
    },
    Rule {
        word: "capture",
        look: Look::Only(&[
            "new capture",
            "your capture",
            "user's capture",
            "capture inbox",
            "daily capture",
            "a capture",
        ]),
        why: "to capture a window stays; the user's own words kept are a user's note",
    },
    Rule {
        word: "preview",
        look: Look::Only(&[
            "web page preview",
            "html preview",
            "preview of a web page",
            "page preview",
        ]),
        why: "to preview a change stays; a `.html` file shown running is a web page",
    },
    Rule {
        word: "handoff",
        look: Look::Only(&[
            "session handoff",
            "handoff session",
            "agent handoff",
            "handoff an agent",
            "handoff command",
        ]),
        why: "a handoff is a note on an issue; starting or following an agent are session commands",
    },
    Rule {
        word: "run",
        look: Look::Only(&[
            "scheduled run",
            "scheduled prompt run",
            "scheduled prompt's run",
            "timer run",
            "timer's run",
        ]),
        why: "a run is a relay's; one time a scheduled prompt is pasted is a scheduled send, and one time a timer starts its service an activation",
    },
    Rule {
        word: "area",
        look: Look::Only(&["project area", "work area", "area of work"]),
        why: "an area is a division of Ahjo's code; what is pursued is a project",
    },
    Rule {
        word: "agent",
        // Never looked for: the glossary defines a saved agent as "an agent
        // setup kept for reuse", so no phrase marks the avoided sense.
        look: Look::Only(&[]),
        why: "only reading tells whether an agent or its kept setup is meant; the setup's old name, profile, is checked on its own",
    },
    Rule {
        word: "ahjo",
        // Never looked for: the software is Ahjo, and no phrase marks the
        // company's sense, which is always Ahjo AI Oy in full.
        look: Look::Only(&[]),
        why: "Ahjo is the software; only reading tells whether the company is meant, and it is Ahjo AI Oy",
    },
    Rule {
        word: "ahjo-ai",
        look: Look::Except(&["github.com/ahjo-ai", "ahjo-ai/", "ahjo ai oy"]),
        why: "Ahjo-AI is only the GitHub organisation, in its URLs and repository slugs; the company is Ahjo AI Oy",
    },
    Rule {
        word: "session",
        look: Look::Only(&[
            "harness session",
            "harness's session",
            "claude code session",
            "claude session",
            "codex session",
        ]),
        why: "a session is a tmux session; a harness's own exchange with its model is a conversation",
    },
    Rule {
        word: "round",
        look: Look::Except(&["=\"round\""]),
        why: "a round is one set of questions on a desk, which only Desk keeps and shows (ALLOWED), and SVG's round joins and caps are its own; one try at a step is an attempt",
    },
    Rule {
        word: "ask",
        look: Look::Only(&["brain ask", "brain's ask"]),
        why: "an ask is an item on a decision desk; the brain's question answering is ask-context",
    },
    Rule {
        word: "human",
        look: Look::Only(&["the human", "human gate", "human step", "human decides"]),
        why: "a human in general stays (a human reads it); the person the system works for is the user, and the gate kind is user",
    },
    Rule {
        word: "role",
        look: Look::Only(&[
            "agent role",
            "agent's role",
            "agent roles",
            "role of an agent",
        ]),
        why: "a seat's role in a relay and a role in a UI stay; an agent is not called a role",
    },
    Rule {
        word: "iteration",
        look: Look::Only(&[
            "step iteration",
            "iteration of a step",
            "iterations of a step",
        ]),
        why: "a loop's iteration in code stays; one try at a step is an attempt",
    },
    Rule {
        word: "character",
        look: Look::Only(&["agent character", "saved character", "agent's character"]),
        why: "a text character and a game character stay; a kept agent setup is a saved agent",
    },
    Rule {
        word: "slot",
        look: Look::Only(&[
            "step slot",
            "slot in a step",
            "agent slot",
            "slots in a step",
        ]),
        why: "a GPU or heavy slot stays; a place in a step for one agent is a seat",
    },
    Rule {
        word: "operator",
        look: Look::Only(&[
            "the operator",
            "operator's",
            "operator decides",
            "operator gate",
        ]),
        why: "an operator in code or a phone operator stays; the person the system works for is the user",
    },
    Rule {
        word: "ticket",
        look: Look::Only(&["beads ticket", "a ticket in", "ticket id", "open tickets"]),
        why: "a support ticket stays; one thing to be done in a store is an issue",
    },
    Rule {
        word: "bot",
        look: Look::Only(&["agent bot", "the bot runs", "bots in a relay", "coding bot"]),
        why: "a Telegram or chat bot stays; a model at work in a harness is an agent",
    },
    Rule {
        word: "pipeline",
        look: Look::Only(&[
            "agent pipeline",
            "relay pipeline",
            "pipeline of agents",
            "pipeline step",
        ]),
        why: "a data or build pipeline stays; a defined chain of agents is a relay",
    },
    Rule {
        word: "lap",
        look: Look::Only(&["step lap", "lap of a step", "laps of a step"]),
        why: "a lap of a race stays; one try at a step is an attempt",
    },
    Rule {
        word: "statement",
        look: Look::Only(&["user statement", "user's statement", "dictated statement"]),
        why: "a bank statement or a code statement stays; the user's own words are a user's note",
    },
];

/// Places where a word under _Avoid_ is the right one: text that holds this
/// phrase in this source (a path, or `help`, or `mcp`).
struct Allowed {
    source: &'static str,
    phrase: &'static str,
    why: &'static str,
}

const ALLOWED: &[Allowed] = &[
    Allowed {
        source: "skills/ahjo/SKILL.md",
        phrase: "brain_ask",
        why: "the exact name of the tool that asks the brain, which an agent has to type",
    },
    Allowed {
        source: "engine/relays/src/conversation_story.rs",
        phrase: "task",
        why: "Claude Code's own name for its helper-agent tool, which a conversation is read for",
    },
    Allowed {
        source: "bin/ahjo/src/lib.rs",
        phrase: "work item",
        why: "the search vocabulary maps the words people use to the command names' words",
    },
    Allowed {
        source: "engine/relays/src/harness/transcript/antigravity.rs",
        phrase: "background task with task id",
        why: "Antigravity's own words, which its transcript is read for",
    },
    Allowed {
        source: "kit/node-kit/src/agent.rs",
        phrase: "hit your usage limit",
        why: "Codex's own words when the quota is used up, which its log is read for",
    },
    Allowed {
        source: "bin/ahjo-desk/",
        phrase: "round",
        why: "Desk puts the user's questions in rounds, the shared glossary's Round",
    },
    Allowed {
        source: "engine/desk/",
        phrase: "round",
        why: "the desk's records keep each ask's rounds, the shared glossary's Round",
    },
    Allowed {
        source: "engine/desk/",
        phrase: "rounds",
        why: "the desk's records keep each ask's rounds, the shared glossary's Round",
    },
    Allowed {
        source: "engine/brain/src/said.rs",
        phrase: "round",
        why: "it reads the pages Desk writes, which name each round, the shared glossary's Round",
    },
    Allowed {
        source: "engine/brain/src/signs.rs",
        phrase: "round",
        why: "it reads the pages Desk writes, which name each round, the shared glossary's Round",
    },
    Allowed {
        source: "engine/desk-model/",
        phrase: "round",
        why: "an ask is read round by round, the shared glossary's Round",
    },
    Allowed {
        source: "engine/desk-model/",
        phrase: "rounds",
        why: "an ask is read round by round, the shared glossary's Round",
    },
    Allowed {
        source: "ARCHITECTURE.md",
        phrase: "rounds, answers, marks",
        why: "the desk's records keep each ask's rounds, the shared glossary's Round",
    },
    Allowed {
        source: "SECURITY.md",
        phrase: "with its rounds, marks and captions",
        why: "a chat reads each ask's rounds, the shared glossary's Round",
    },
    Allowed {
        source: "CODING_STANDARDS.md",
        phrase: "`--role` was stored as `agent id` and shown as role, and `session stem`",
        why: "the rule's reason quotes the old names it replaced",
    },
];

/// One word under _Avoid_: the words it is, the glossary word to use and
/// whether the glossary narrows it, as in "task (on its own)".
#[derive(Debug)]
struct Avoided {
    word: String,
    instead: String,
    narrowed: bool,
}

/// The repository's root.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The shared glossary, `/srv/GLOSSARY.md`, lives beside the repository and
/// not in it. The lines of it this test reads (entries, bold words, _Also_
/// and _Avoid_) are kept here, so every checkout reads the same words; on a
/// machine with `/srv` a test fails when they differ from the glossary's own.
const SHARED: &str = "bin/ahjo/tests/words/srv-glossary.txt";

/// The lines of a glossary this test reads: each entry's line, each _Also_
/// and _Avoid_ line, and every other bold word on a line of its own.
fn read_lines(glossary: &str) -> String {
    let mut out = String::new();
    for line in glossary.lines() {
        let heading = line.starts_with("**") && line.trim_end().ends_with(':');
        if heading || line.starts_with("_Also_: ") || line.starts_with("_Avoid_: ") {
            out.push_str(line.trim_end());
            out.push('\n');
        } else {
            for bold in line.split("**").skip(1).step_by(2) {
                out.push_str(&format!("**{bold}**\n"));
            }
        }
    }
    out
}

/// What `SHARED` keeps of the shared glossary, and what the glossary now
/// says when this machine has it.
fn shared_glossary() -> (String, Option<String>) {
    let kept = std::fs::read_to_string(root().join(SHARED)).unwrap();
    let live = std::fs::read_to_string("/srv/GLOSSARY.md")
        .ok()
        .map(|text| read_lines(&text));
    (kept, live)
}

/// Every word under _Avoid_ in both glossaries, and the words they define.
fn glossaries() -> (Vec<Avoided>, BTreeSet<String>) {
    let texts = [
        (
            "GLOSSARY.md",
            std::fs::read_to_string(root().join("GLOSSARY.md")).unwrap(),
        ),
        (SHARED, shared_glossary().0),
    ];
    let mut avoided = Vec::new();
    let mut defined = BTreeSet::new();
    for (name, text) in &texts {
        let before = avoided.len();
        let mut instead = String::new();
        for line in text.lines() {
            // A word in bold is one the glossary defines, the first on a
            // line that starts with one being the entry's own.
            let bold: Vec<&str> = line.split("**").skip(1).step_by(2).collect();
            defined.extend(bold.iter().map(|word| word.to_lowercase()));
            if line.starts_with("**") && line.trim_end().ends_with(':') {
                instead = bold[0].to_owned();
            } else if let Some(also) = line.strip_prefix("_Also_: ") {
                defined.extend(also.split(", ").map(str::to_lowercase));
            } else if let Some(list) = line.strip_prefix("_Avoid_: ") {
                for item in split_outside_brackets(list) {
                    let (word, narrowed) = match item.split_once(" (") {
                        Some((word, _)) => (word, true),
                        None => (item, false),
                    };
                    assert!(
                        !instead.is_empty(),
                        "{name}: _Avoid_ before any entry: {line}"
                    );
                    avoided.push(Avoided {
                        word: word.trim().to_lowercase(),
                        instead: instead.clone(),
                        narrowed,
                    });
                }
            }
        }
        // A glossary whose shape this reading no longer knows would leave
        // nothing to look for, and every check would pass.
        assert!(
            avoided.len() - before >= 10,
            "{name}: only {} words read under _Avoid_",
            avoided.len() - before
        );
    }
    (avoided, defined)
}

fn split_outside_brackets(list: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, ch) in list.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                items.push(list[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    items.push(list[start..].trim());
    items
}

/// Finds avoided words in what people and agents read.
pub struct Check {
    /// Per avoided word: the phrases it is found as, the phrases that excuse
    /// it, and the glossary word to use.
    looks: Vec<(Vec<Vec<String>>, Vec<String>, String)>,
    allowed_used: Vec<bool>,
    found: Vec<String>,
}

impl Check {
    pub fn new() -> Check {
        let (avoided, defined) = glossaries();
        let mut looks = Vec::new();
        let mut problems = Vec::new();
        // A word avoided in several entries is avoided outright when one of
        // them does not narrow it, and says that entry's word.
        let mut merged: BTreeMap<&str, &Avoided> = BTreeMap::new();
        for entry in &avoided {
            let kept = merged.entry(&entry.word).or_insert(entry);
            if kept.narrowed && !entry.narrowed {
                *kept = entry;
            }
        }
        for avoided in merged.into_values() {
            let rule = RULES.iter().find(|rule| rule.word == avoided.word);
            let (phrases, except) = match rule.map(|rule| &rule.look) {
                Some(Look::Except(except)) => (vec![avoided.word.as_str()], *except),
                Some(Look::Only(phrases)) => (phrases.to_vec(), &[][..]),
                None if avoided.narrowed || defined.contains(&avoided.word) => {
                    problems.push(format!(
                        "“{}” is avoided only in one sense (glossary: {}); give it a rule in RULES",
                        avoided.word, avoided.instead
                    ));
                    continue;
                }
                None => (vec![avoided.word.as_str()], &[][..]),
            };
            looks.push((
                phrases.iter().map(|phrase| words(phrase)).collect(),
                except.iter().map(|phrase| phrase.to_lowercase()).collect(),
                avoided.instead.clone(),
            ));
        }
        for why in RULES
            .iter()
            .map(|r| r.why)
            .chain(ALLOWED.iter().map(|a| a.why))
        {
            if why.trim().is_empty() {
                problems.push("every entry in RULES and ALLOWED says why".into());
            }
        }
        // A rule for a word neither glossary avoids is stale.
        for rule in RULES {
            if !avoided.iter().any(|a| a.word == rule.word) {
                problems.push(format!(
                    "RULES has “{}”, which no glossary avoids",
                    rule.word
                ));
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        Check {
            looks,
            allowed_used: vec![false; ALLOWED.len()],
            found: Vec::new(),
        }
    }

    /// Checks `text` from `source`, whose first line is line `first` there.
    /// A phrase may run across lines, as wrapped prose does.
    pub fn text(&mut self, source: &str, first: usize, text: &str) {
        let text = &split_camel_case(text);
        let lower = text.to_lowercase();
        let tokens = tokens(&lower);
        for (phrases, except, instead) in &self.looks {
            for phrase in phrases {
                for (start, end) in matches(&lower, &tokens, phrase) {
                    let from = lower[..start].rfind('\n').map_or(0, |at| at + 1);
                    let to = lower[end..].find('\n').map_or(lower.len(), |at| end + at);
                    let line = &lower[from..to];
                    if line.contains("_avoid_:")
                        || covered(&lower, start, end, except.iter().map(String::as_str))
                    {
                        continue;
                    }
                    let allowed = ALLOWED.iter().position(|allowed| {
                        source.starts_with(allowed.source)
                            && covered(&lower, start, end, [allowed.phrase.to_lowercase().as_str()])
                    });
                    if let Some(i) = allowed {
                        self.allowed_used[i] = true;
                        continue;
                    }
                    let at = first + lower[..start].matches('\n').count();
                    self.found.push(format!(
                        "{source}:{at}: “{}” (say {instead}) in: {}",
                        &lower[start..end],
                        text.get(from..to).unwrap_or(line).trim()
                    ));
                }
            }
        }
    }

    /// The findings, and an allowed place among `sources` that no longer
    /// says its word.
    pub fn finish(self, sources: &[&str]) -> Vec<String> {
        let mut found = self.found;
        for (allowed, used) in ALLOWED.iter().zip(self.allowed_used) {
            if !used && sources.iter().any(|s| allowed.source.starts_with(s)) {
                found.push(format!(
                    "ALLOWED has “{}” in {}, which no longer says it",
                    allowed.phrase, allowed.source
                ));
            }
        }
        found
    }
}

/// `text` with a space where a name in camel case goes from a lower-case
/// letter or digit to a capital, so `WorkflowRun` reads as `Workflow Run`.
fn split_camel_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before: Option<char> = None;
    for ch in text.chars() {
        if ch.is_uppercase() && before.is_some_and(|b| b.is_lowercase() || b.is_ascii_digit()) {
            out.push(' ');
        }
        out.push(ch);
        before = Some(ch);
    }
    out
}

/// The words of `text` in lower case.
fn words(text: &str) -> Vec<String> {
    tokens(&text.to_lowercase())
        .into_iter()
        .map(|(word, _, _)| word.to_owned())
        .collect()
}

/// The words of a lower-case text, each with where it starts and ends.
fn tokens(lower: &str) -> Vec<(&str, usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, ch) in lower.char_indices().chain([(lower.len(), ' ')]) {
        match (ch.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((&lower[s..i], s, i));
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// Where `phrase` stands in `lower`, read as `tokens`: its words apart only
/// by white space, hyphens or underscores, or a possessive's apostrophe, its last
/// word also in the plural.
fn matches(lower: &str, tokens: &[(&str, usize, usize)], phrase: &[String]) -> Vec<(usize, usize)> {
    let Some((last, first)) = phrase.split_last() else {
        return Vec::new();
    };
    let plural = |word: &str| {
        word == last
            || word.strip_suffix('s') == Some(last)
            || word.strip_suffix("es") == Some(last)
            || last
                .strip_suffix('y')
                .is_some_and(|stem| word.strip_suffix("ies") == Some(stem))
    };
    tokens
        .windows(phrase.len())
        .filter(|window| {
            window
                .iter()
                .zip(first)
                .all(|((word, _, _), want)| word == want)
                && plural(window[phrase.len() - 1].0)
                && window.windows(2).all(|pair| {
                    let gap = &lower[pair[0].2..pair[1].1];
                    gap.chars()
                        .all(|c| c.is_whitespace() || matches!(c, '-' | '_'))
                        || matches!(gap, "'" | "’") && pair[1].0 == "s"
                })
        })
        .map(|window| (window[0].1, window[phrase.len() - 1].2))
        .collect()
}

/// Whether one of `phrases` stands in `lower` around `start..end`, a space
/// in a phrase standing for any run of white space, as a wrapped line has.
fn covered<'a>(
    lower: &str,
    start: usize,
    end: usize,
    phrases: impl IntoIterator<Item = &'a str>,
) -> bool {
    let hay = lower.as_bytes();
    phrases.into_iter().any(|phrase| {
        (0..=start).any(|at| {
            let mut i = at;
            for &byte in phrase.as_bytes() {
                if byte == b' ' {
                    if !hay.get(i).is_some_and(u8::is_ascii_whitespace) {
                        return false;
                    }
                    while hay.get(i).is_some_and(u8::is_ascii_whitespace) {
                        i += 1;
                    }
                } else if hay.get(i) == Some(&byte) {
                    i += 1;
                } else {
                    return false;
                }
            }
            end <= i
        })
    })
}

/// The Markdown files under `dir`, or `dir` itself when it is one.
fn markdown(dir: &Path, out: &mut Vec<PathBuf>) {
    if dir.is_dir() {
        for entry in std::fs::read_dir(dir).unwrap() {
            markdown(&entry.unwrap().path(), out);
        }
    } else if dir.extension().is_some_and(|e| e == "md") {
        out.push(dir.to_owned());
    }
}

/// The Rust files under `dir` the app runs: not a test file, nor a module
/// declared only for tests.
fn app_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut files = Vec::new();
    rust_files(dir, &mut files);
    let mut tests = BTreeSet::new();
    for file in &files {
        let source = std::fs::read_to_string(file).unwrap();
        for name in test_modules(&source) {
            let stem = file.file_stem().unwrap().to_str().unwrap();
            let base = if matches!(stem, "lib" | "main" | "mod") {
                file.parent().unwrap().to_owned()
            } else {
                file.with_extension("")
            };
            tests.insert(base.join(format!("{name}.rs")));
            tests.insert(base.join(name));
        }
    }
    out.extend(files.into_iter().filter(|file| {
        !tests.iter().any(|test| file.starts_with(test))
            && !file.iter().any(|part| part == "tests")
            && !file.to_str().unwrap().ends_with("tests.rs")
    }));
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The length of the `#[cfg(..)]` that `rest` starts with when it builds
/// only for tests, as `#[cfg(test)]` and `#[cfg(all(test, unix))]` do.
fn test_cfg(rest: &[char]) -> Option<usize> {
    const OPEN: &str = "#[cfg(";
    if rest.len() < OPEN.len() || rest[..OPEN.len()].iter().copied().ne(OPEN.chars()) {
        return None;
    }
    let len = rest.iter().position(|&c| c == ']')? + 1;
    let attribute: String = rest[..len].iter().collect();
    let only_tests = (attribute == "#[cfg(test)]" || attribute.starts_with("#[cfg(all(test,"))
        && !attribute.contains("not(test");
    only_tests.then_some(len)
}

/// The names of modules declared `#[cfg(test)] mod name;` (or under any
/// other attribute [`test_cfg`] reads as tests only).
fn test_modules(source: &str) -> Vec<String> {
    let chars: Vec<char> = source.chars().collect();
    let mut afters = Vec::new();
    for (at, _) in source.char_indices().filter(|(_, c)| *c == '#') {
        let index = source[..at].chars().count();
        if let Some(len) = test_cfg(&chars[index..]) {
            afters.push(chars[index + len..].iter().collect::<String>());
        }
    }
    afters
        .iter()
        .map(String::as_str)
        .filter_map(|after| {
            let item = after.trim_start().strip_prefix("mod ")?;
            let (name, rest) = item.split_once(|c: char| !c.is_alphanumeric() && c != '_')?;
            (rest.is_empty() || item[name.len()..].trim_start().starts_with(';'))
                .then(|| name.to_owned())
        })
        .collect()
}

/// The string literals of Rust `source` outside `#[cfg(test)]` items, each
/// with its line, escapes read as the characters they stand for.
fn literals(source: &str) -> Vec<(usize, String)> {
    let s: Vec<char> = source.chars().collect();
    let at = |i: usize, text: &str| {
        text.chars()
            .enumerate()
            .all(|(k, c)| s.get(i + k) == Some(&c))
    };
    let mut out = Vec::new();
    let (mut i, mut line, mut depth) = (0, 1, 0usize);
    let mut pending = false;
    let mut skipping: Option<usize> = None;
    while i < s.len() {
        let c = s[i];
        let ident = |i: usize| i > 0 && (s[i - 1].is_alphanumeric() || s[i - 1] == '_');
        if at(i, "//") {
            while i < s.len() && s[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if at(i, "/*") {
            let mut nest = 0;
            while i < s.len() {
                if at(i, "/*") {
                    nest += 1;
                    i += 2;
                } else if at(i, "*/") {
                    nest -= 1;
                    i += 2;
                    if nest == 0 {
                        break;
                    }
                } else {
                    line += usize::from(s[i] == '\n');
                    i += 1;
                }
            }
            continue;
        }
        if let Some(len) = test_cfg(&s[i..]) {
            pending = true;
            i += len;
            continue;
        }
        // A raw string: r"..", r#".."#, br"..".
        if c == 'r' && !ident(i) || c == 'b' && s.get(i + 1) == Some(&'r') && !ident(i) {
            let mut j = i + if c == 'b' { 2 } else { 1 };
            let mut hashes = 0;
            while s.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if s.get(j) == Some(&'"') {
                let close: String = std::iter::once('"')
                    .chain(std::iter::repeat_n('#', hashes))
                    .collect();
                let begin = j + 1;
                let mut k = begin;
                while k < s.len() && !at(k, &close) {
                    k += 1;
                }
                let text: String = s[begin..k].iter().collect();
                if skipping.is_none() {
                    out.push((line, text.clone()));
                }
                line += text.matches('\n').count();
                i = k + close.chars().count();
                continue;
            }
        }
        match c {
            '"' => {
                let start = line;
                let mut text = String::new();
                i += 1;
                while i < s.len() && s[i] != '"' {
                    if s[i] == '\\' {
                        i += 1;
                        match s.get(i) {
                            Some('n' | 't' | 'r') => text.push(' '),
                            Some('\n') => {
                                line += 1;
                                while s.get(i + 1).is_some_and(|c| c.is_whitespace()) {
                                    i += 1;
                                    line += usize::from(s[i] == '\n');
                                }
                                text.push(' ');
                            }
                            Some(&other) => text.push(other),
                            None => {}
                        }
                    } else {
                        line += usize::from(s[i] == '\n');
                        text.push(s[i]);
                    }
                    i += 1;
                }
                if skipping.is_none() {
                    out.push((start, text));
                }
            }
            '\'' => {
                // A char literal, or a lifetime.
                if s.get(i + 1) == Some(&'\\') {
                    i += 2;
                    while i < s.len() && s[i] != '\'' {
                        i += 1;
                    }
                } else if s.get(i + 2) == Some(&'\'') {
                    i += 2;
                }
            }
            '{' => {
                if pending {
                    skipping.get_or_insert(depth);
                    pending = false;
                }
                depth += 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if skipping == Some(depth) {
                    skipping = None;
                }
            }
            ';' => pending = false,
            '\n' => line += 1,
            _ => {}
        }
        i += 1;
    }
    out
}

/// The words an app's string literal shows, without its format arguments
/// (`{name}`, `{:.1}`) each read as `#`, when it has a space or starts as a capitalised word
/// does. Ids, keys, selectors and variable names have neither.
fn shown(text: &str) -> Option<String> {
    let mut words = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        words.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if !after[..close].contains([' ', '{']) => {
                words.push('#');
                rest = &after[close + 1..];
            }
            _ => {
                words.push('{');
                rest = after;
            }
        }
    }
    words.push_str(rest);
    let mut chars = words.trim_start().chars();
    let capitalised = chars.next().is_some_and(char::is_uppercase)
        && chars.next().is_some_and(char::is_lowercase);
    (words.trim().contains(char::is_whitespace) || capitalised).then_some(words)
}

/// The docs, skills and the strings of apps, nodes, contracts and the
/// engine: each finding.
fn check_sources() -> Vec<String> {
    let root = root();
    let mut check = Check::new();
    let mut docs = Vec::new();
    for doc in [
        "VISION.md",
        "DESIGN.md",
        "ARCHITECTURE.md",
        "CODING_STANDARDS.md",
        "SECURITY.md",
        "docs",
        "skills/ahjo",
        "skills/change-ahjo",
    ] {
        markdown(&root.join(doc), &mut docs);
    }
    let adr = root.join("docs/adr");
    for doc in docs.iter().filter(|doc| !doc.starts_with(&adr)) {
        let name = doc
            .strip_prefix(&root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        check.text(&name, 1, &std::fs::read_to_string(doc).unwrap());
    }
    let mut apps = Vec::new();
    for area in std::fs::read_dir(root.join("areas")).unwrap() {
        let app = area.unwrap().path().join("app/src");
        if app.is_dir() {
            app_sources(&app, &mut apps);
        }
    }
    for app in [
        "bin/ahjo-swarm/src",
        "bin/ahjo-brain/src",
        "bin/ahjo-desk/src",
        "kit/app-kit/src",
        "kit/app-shell/src",
    ] {
        app_sources(&root.join(app), &mut apps);
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for app in &apps {
        let name = app
            .strip_prefix(&root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        for (line, text) in literals(&std::fs::read_to_string(app).unwrap()) {
            if let Some(words) = shown(&text) {
                *counts.entry(name.clone()).or_default() += 1;
                check.text(&name, line, &words);
            }
        }
    }
    assert!(counts.len() > 50, "too few app sources read: {counts:?}");
    let mut nodes = Vec::new();
    for area in std::fs::read_dir(root.join("areas")).unwrap() {
        let area = area.unwrap().path();
        for side in ["node/src", "contract/src"] {
            if area.join(side).is_dir() {
                app_sources(&area.join(side), &mut nodes);
            }
        }
    }
    for engine in std::fs::read_dir(root.join("engine")).unwrap() {
        let src = engine.unwrap().path().join("src");
        if src.is_dir() {
            app_sources(&src, &mut nodes);
        }
    }
    for dir in ["kit/node-kit/src", "kit/core/src", "bin/ahjo/src"] {
        app_sources(&root.join(dir), &mut nodes);
    }
    // Upgrade code must name the old words it moves a stored file off.
    nodes.retain(|file| {
        let stem = file.file_stem().unwrap().to_str().unwrap();
        !stem.contains("migrat") && !stem.contains("upgrade")
    });
    let mut node_counts: BTreeMap<String, usize> = BTreeMap::new();
    for node in &nodes {
        let name = node
            .strip_prefix(&root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        for (line, text) in literals(&std::fs::read_to_string(node).unwrap()) {
            if let Some(words) = shown(&text) {
                *node_counts.entry(name.clone()).or_default() += 1;
                check.text(&name, line, &words);
            }
        }
    }
    assert!(
        node_counts.len() > 100,
        "too few node, contract and engine sources read: {}",
        node_counts.len()
    );
    check.finish(&[
        "VISION",
        "DESIGN",
        "ARCHITECTURE",
        "CODING",
        "SECURITY",
        "docs",
        "skills",
        "areas",
        "bin",
        "kit",
    ])
}

#[test]
fn docs_skills_and_code_strings_say_the_glossary_words() {
    let found = check_sources();
    assert!(
        found.is_empty(),
        "{} found:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// Where `/srv` is, the words kept from its glossary are the glossary's own;
/// everywhere else (a CI checkout) the kept words are all there is to read.
/// A machine that should have `/srv` and does not fails here.
#[test]
fn the_shared_glossary_words_kept_here_are_current() {
    let (kept, live) = shared_glossary();
    match live {
        Some(live) => assert!(
            live == kept,
            "{SHARED} differs from /srv/GLOSSARY.md; it should read:\n{live}"
        ),
        None => assert!(
            std::env::var_os("CI").is_some(),
            "/srv/GLOSSARY.md is missing on a machine that is not CI"
        ),
    }
}

#[test]
fn a_name_in_camel_case_is_read_as_its_words() {
    let mut check = Check::new();
    check.text("test", 1, "the GateResponse and a WorkflowRun");
    let found = check.found.join("\n");
    assert!(found.contains("“workflow run”"), "{found}");
}

/// A property name a client writes is read as its words, in backticks: a
/// narrowed word's phrase is still found, and Beads' `task` is not.
#[test]
fn a_property_name_is_read_as_its_words() {
    let mut check = Check::new();
    check.text("test", 1, "`edge_id`\n`task`");
    let found = check.found.join("\n");
    assert!(
        found.contains("“edge_id”") && !found.contains("task"),
        "{found}"
    );
}

#[test]
fn app_literals_are_read_as_written() {
    let source = "fn a() { let s = \"Say \\\"hi\\\"\\n\"; let c = '\"'; let l: &'a str = r#\"raw \"x\"\"#; }\n// \"comment\"\n#[cfg(test)]\nmod tests {\n    const X: &str = \"test only\";\n}\nconst Y: &str = \"after\";\n#[cfg(test)]\nmod journey;\n#[cfg(all(test, unix))]\nmod tmux {\n    const Z: &str = \"unix test\";\n}\n#[cfg(all(test, unix))]\nmod against;\n";
    let found: Vec<String> = literals(source).into_iter().map(|(_, text)| text).collect();
    assert_eq!(found, ["Say \"hi\" ", "raw \"x\"", "after"]);
    assert_eq!(test_modules(source), ["journey", "against"]);
}
