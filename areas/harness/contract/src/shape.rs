//! What shapes an agent started in a folder: the instruction files that
//! load, the skills it sees, its hooks, the settings that change how it
//! behaves and the servers that give it tools, each with the file it comes
//! from. Also the edits the page makes to them. Typed wire data; no I/O.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A file changed on disk since it was read: read it again.
pub const STALE: &str = "harness_stale";
/// A request names something that is not there (a hook, a file, a key).
pub const NOT_FOUND: &str = "harness_not_found";
/// A request that cannot be done as asked.
pub const INVALID: &str = "harness_invalid";

/// A coding agent's program Ahjo knows, and what it does for it here.
#[derive(Debug)]
pub struct Harness {
    /// The id the tools report uses; a [`Shape`] answers with it.
    pub id: &'static str,
    /// Its name in `session list`.
    pub session: &'static str,
    /// Its name as the user reads it.
    pub name: &'static str,
    /// Ahjo reads what it gets; false until its reader is written.
    pub reads: bool,
    /// Ahjo changes its hooks and settings; otherwise it only shows them.
    pub edits: bool,
    /// The events its hooks run on, in the order they come in a session.
    pub events: &'static [&'static str],
}

/// The harnesses, in the order the page offers them.
pub const HARNESSES: &[Harness] = &[
    Harness {
        id: "claude",
        session: "claude-code",
        name: "Claude Code",
        reads: true,
        edits: true,
        events: &[
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PermissionRequest",
            "PostToolUse",
            "PostToolUseFailure",
            "Notification",
            "SubagentStart",
            "SubagentStop",
            "Stop",
            "PreCompact",
            "SessionEnd",
        ],
    },
    Harness {
        id: "codex",
        session: "openai-codex",
        name: "Codex",
        reads: true,
        edits: true,
        events: &[
            "SessionStart",
            "UserPromptSubmit",
            "PreModelRequest",
            "PostModelRequest",
            "PreToolUse",
            "PermissionRequest",
            "PostToolUse",
            "SubagentStart",
            "SubagentStop",
            "Stop",
            "Interrupt",
            "PreCompact",
            "PostCompact",
            "SessionEnd",
        ],
    },
    Harness {
        id: "grok",
        session: "grok-build",
        name: "Grok Build",
        reads: true,
        edits: false,
        events: &[
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PostToolUse",
            "PostToolUseFailure",
            "PermissionDenied",
            "Notification",
            "SubagentStart",
            "SubagentStop",
            "Stop",
            "StopFailure",
            "StopCancelled",
            "PreCompact",
            "PostCompact",
            "SessionEnd",
        ],
    },
    Harness {
        id: "pi",
        session: "pi",
        name: "Pi",
        reads: true,
        edits: false,
        events: &[
            "resources_discover",
            "project_trust",
            "session_start",
            "session_info_changed",
            "session_before_switch",
            "session_before_fork",
            "session_before_compact",
            "session_compact",
            "session_compact_failed",
            "session_shutdown",
            "session_before_tree",
            "session_tree",
            "context",
            "context_with_system",
            "before_provider_headers",
            "before_provider_request",
            "provider_stream_event",
            "after_provider_response",
            "before_agent_start",
            "agent_start",
            "agent_end",
            "agent_before_settle",
            "agent_settled",
            "cache_warming_decision",
            "mcp_servers_change",
            "turn_start",
            "turn_end",
            "message_start",
            "message_update",
            "message_end",
            "tool_execution_start",
            "tool_execution_update",
            "tool_execution_end",
            "model_select",
            "thinking_level_select",
            "tool_call",
            "tool_result",
            "user_bash",
            "input",
            "ui_prompt_start",
            "ui_prompt_end",
        ],
    },
    Harness {
        id: "agy",
        session: "antigravity",
        name: "Antigravity",
        reads: true,
        edits: false,
        events: &[
            "SessionStart",
            "PreInvocation",
            "PreToolUse",
            "PostToolUse",
            "PostInvocation",
            "Stop",
        ],
    },
    Harness {
        id: "freehand",
        session: "freehand",
        name: "Freehand",
        reads: true,
        edits: false,
        events: &["on_session_start", "pre_bash", "post_bash", "post_turn"],
    },
];

/// The harness `named` by its id, its name in `session list` or the name
/// the user reads, in any case.
pub fn harness(named: &str) -> Option<&'static Harness> {
    let named = named.trim();
    HARNESSES.iter().find(|h| {
        [h.id, h.session, h.name]
            .iter()
            .any(|n| n.eq_ignore_ascii_case(named))
    })
}

/// The events a harness's hooks can run on; none for one Ahjo has no list
/// of.
pub fn events(named: &str) -> &'static [&'static str] {
    harness(named).map_or(&[], |h| h.events)
}

/// How the state a thing is shown in (it loads, it is on, it wins) is
/// known. Only the readers of Claude Code and Codex leave it out: theirs
/// follow the rules written beside their code. Any other reader gives one
/// for each thing it shows.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// A run of the harness showed it act so. The reader says which
    /// version, and how.
    Observed,
    /// It follows from the harness's documentation or source, or from a run
    /// of another version, and no run of the installed one showed it.
    Inferred,
    /// It cannot be told from the files: the state shown is not to be
    /// relied on, and `why` says what is missing.
    Unknown,
}

/// A way an agent is run, where the harness treats them differently.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// In a terminal, with someone who can answer it.
    Interactive,
    /// One prompt in, one answer out.
    Headless,
    /// In a relay's seat.
    Relay,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Interactive => "interactive",
            Mode::Headless => "headless",
            Mode::Relay => "relay",
        }
    }
}

/// Something that holds for an agent started here and is no file or entry
/// of one: its model, its trust in the folder, what its MCP client can do.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct Fact {
    /// `model`, `profile`, `trust`, `mcp`, `override`, `mode`, `version`, or a word
    /// the harness uses itself.
    pub about: String,
    /// What it is; none when it cannot be known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub basis: Basis,
    /// What it rests on: a file, a variable, a documentation page or a
    /// command. A file is its full path and nothing more (its key or line
    /// goes in `why`): a chat is given the fact only when it may see that
    /// file.
    pub from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The modes it holds in; empty for every one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<Mode>,
}

/// Where a thing comes from, as the user thinks of it.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Set by the machine's administrator (`/etc`).
    Managed,
    /// The user's own, for every folder (`~/.claude`, `~/.codex`).
    #[default]
    User,
    /// A folder above the project, on the way down to it.
    Ancestor,
    /// The project the folder belongs to: its root down to the folder.
    Project,
    /// The user's own for this project only, kept out of Git.
    Local,
    /// What the harness wrote down for itself about this project.
    Memory,
    /// Pulled in by another instruction file (`@path`).
    Import,
    /// Shipped with the harness or a plugin.
    Plugin,
}

impl Origin {
    pub fn word(self) -> &'static str {
        match self {
            Origin::Managed => "managed",
            Origin::User => "user",
            Origin::Ancestor => "ancestor",
            Origin::Project => "project",
            Origin::Local => "local",
            Origin::Memory => "memory",
            Origin::Import => "import",
            Origin::Plugin => "plugin",
        }
    }
}

/// Whether a thing reaches the agent, and when.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Load {
    /// At the start, before the first word.
    #[default]
    Start,
    /// Not at the start but later: when the agent touches a file it applies
    /// to, or, for a skill kept out of the prompt, when it is asked for by name.
    Later,
    /// Present but kept out (excluded, switched off, shadowed, over a cap).
    Off,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct Shape {
    /// The folder, as given and as the node resolved it.
    pub dir: String,
    pub harness: String,
    /// The project root the harness finds for the folder, if any.
    pub root: Option<String>,
    pub home_dir: String,
    pub instructions: Vec<Instruction>,
    pub skills: Vec<SeenSkill>,
    pub hooks: Vec<Hook>,
    pub settings: Vec<Setting>,
    pub servers: Vec<Server>,
    /// The files read for hooks and settings, present or not: where a new
    /// hook or setting can go.
    pub files: Vec<Source>,
    /// What the node could not read or is not sure of, in words.
    pub notes: Vec<String>,
    /// What holds for the agent besides these: its model, its trust.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<Fact>,
    /// A change to a hook may name its matcher. An older node refuses one
    /// that does.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub takes_matcher: bool,
}

/// An instruction file, in the order the harness reads them.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct Instruction {
    /// The path the harness reads.
    pub path: String,
    /// Where a link leads, when the path is one: what an edit changes.
    pub target: Option<String>,
    pub origin: Origin,
    pub load: Load,
    pub bytes: u64,
    /// How many of its bytes the harness reads, when not all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reads: Option<u64>,
    pub lines: u32,
    /// Why it loads later or not at all, or what it is part of.
    pub why: Option<String>,
    /// The file that brings it in: the one that imports it, or the
    /// settings file that names it. Without that file it is not read.
    pub from: Option<String>,
    /// How its state is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<Basis>,
    /// The modes that state holds in; empty for every one. A mode nobody
    /// checked is named in a `mode` [`Fact`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<Mode>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct SeenSkill {
    pub name: String,
    pub description: String,
    /// Its `SKILL.md`.
    pub path: String,
    /// Where a linked skill's folder leads.
    pub target: Option<String>,
    pub origin: Origin,
    pub load: Load,
    pub why: Option<String>,
    /// How its state is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<Basis>,
    /// The modes that state holds in; empty for every one. A mode nobody
    /// checked is named in a `mode` [`Fact`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<Mode>,
}

/// One hook: when `event` happens (and `matcher` matches), run `command`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct Hook {
    pub event: String,
    pub matcher: Option<String>,
    /// `command`, `prompt`, `http`, …: what the harness runs.
    pub kind: String,
    /// The command, prompt or URL. For a chat `(set, not shown …)`
    /// stands for what may be a secret.
    pub run: String,
    pub timeout: Option<u64>,
    pub status: Option<String>,
    pub file: String,
    pub origin: Origin,
    pub on: bool,
    /// What the user should know: it waits to be trusted, say.
    pub note: Option<String>,
    pub at: HookAt,
    /// How its state is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<Basis>,
    /// The modes that state holds in; empty for every one. A mode nobody
    /// checked is named in a `mode` [`Fact`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<Mode>,
}

/// Where a hook sits in its file: the event, its group and its place.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(default)]
pub struct HookAt {
    pub event: String,
    pub group: usize,
    pub index: usize,
    /// Switched off: kept aside by Ahjo (`index` in its list), for a
    /// harness that has no switch of its own.
    pub parked: bool,
    /// The name the harness gives it, where its file names hooks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A setting as one file sets it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct Setting {
    /// Its key, dotted: `permissions.deny`, `model`.
    pub key: String,
    /// For a chat `(set, not shown …)` in it stands for what may be a secret.
    pub value: serde_json::Value,
    pub file: String,
    pub origin: Origin,
    /// A file read later sets it again, and wins.
    pub overridden: bool,
    /// Why it does not hold, where no later file is the reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// How its state is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<Basis>,
    /// The modes that state holds in; empty for every one. A mode nobody
    /// checked is named in a `mode` [`Fact`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<Mode>,
}

/// A server that gives the agent tools (MCP).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct Server {
    pub name: String,
    /// Its command line, or its URL.
    pub run: String,
    pub file: String,
    pub origin: Origin,
    pub on: bool,
    pub why: Option<String>,
    /// How its state is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<Basis>,
    /// The modes that state holds in; empty for every one. A mode nobody
    /// checked is named in a `mode` [`Fact`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<Mode>,
}

/// A file the harness reads hooks or settings from.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct Source {
    pub path: String,
    pub origin: Origin,
    pub present: bool,
    /// Hooks can be added here.
    pub hooks: bool,
}

/// A file's text and its version, as read.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct Text {
    pub path: String,
    /// Where the bytes are, when the path is a link.
    pub target: Option<String>,
    pub text: String,
    /// What a write must name to replace this text; empty for a file that
    /// is not there yet.
    pub etag: String,
}

/// Replace a file’s text if its version still matches. It goes by the file
/// alone, so it also writes one of a harness whose hooks and settings Ahjo
/// only shows.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Write {
    /// The file to save.
    pub path: String,
    /// The complete replacement text.
    pub text: String,
    /// The version returned by read. Use an empty string to create a file.
    pub etag: String,
}

/// How what stands for a value that a chat is not shown begins. A tag may follow, by
/// which an edit that gives it back unchanged keeps the value.
pub const NOT_SHOWN: &str = "(set, not shown";

/// Whether something in `text` stands for a value that is not shown, or did
/// until it was damaged: `not shown` and a tag.
pub fn not_shown(text: &str) -> bool {
    const WORDS: &str = "not shown ";
    text.contains(NOT_SHOWN)
        || text.match_indices(WORDS).any(|(at, _)| {
            let tag: Vec<char> = text[at + WORDS.len()..].chars().take(8).collect();
            tag.len() == 8 && tag.iter().all(char::is_ascii_hexdigit)
        })
}

/// A hook as the page writes it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct HookSpec {
    pub event: String,
    /// None keeps that of a hook that is there; an empty one takes it away.
    pub matcher: Option<String>,
    /// None keeps what a hook that is there runs.
    pub command: Option<String>,
    /// None keeps that of a hook that is there; 0 takes it away.
    pub timeout: Option<u64>,
}

/// A hook as it was read: one at its place that is not this has moved or
/// changed since, and is not touched.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct HookWas {
    pub run: String,
    /// Empty for none. None where the caller does not say, as an older app.
    pub matcher: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HookChange {
    Add {
        hook: HookSpec,
    },
    Set {
        at: HookAt,
        was: HookWas,
        hook: HookSpec,
    },
    Remove {
        at: HookAt,
        was: HookWas,
    },
    /// Off keeps the hook where Ahjo can put it back.
    Switch {
        at: HookAt,
        was: HookWas,
        on: bool,
    },
}

/// A change to the hooks in one settings file of one harness.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct HookEdit {
    pub harness: String,
    pub file: String,
    pub change: HookChange,
}

/// Set `key` in `file` to `value`, or take it out with `null`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct SettingEdit {
    pub harness: String,
    pub file: String,
    pub key: String,
    pub value: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_harness_is_found_by_each_of_its_names() {
        for (named, id) in [
            ("claude", "claude"),
            ("claude-code", "claude"),
            ("Claude Code", "claude"),
            ("openai-codex", "codex"),
            ("Codex", "codex"),
            ("grok", "grok"),
            ("grok-build", "grok"),
            ("Grok Build", "grok"),
            ("pi", "pi"),
            ("agy", "agy"),
            ("Antigravity", "agy"),
            (" freehand ", "freehand"),
        ] {
            assert_eq!(harness(named).map(|h| h.id), Some(id), "{named}");
        }
        for named in ["", "cla", "gemini", "claude codex"] {
            assert!(harness(named).is_none(), "{named:?}");
        }
    }

    /// Clients read these results today: a field added since is there only
    /// when a reader has something to say in it.
    #[test]
    fn a_result_that_says_nothing_new_has_no_new_field() {
        let shape = Shape {
            instructions: vec![Instruction::default()],
            skills: vec![SeenSkill::default()],
            hooks: vec![Hook::default()],
            settings: vec![Setting::default()],
            servers: vec![Server::default()],
            ..Shape::default()
        };
        let text = serde_json::to_string(&shape).unwrap();
        for field in ["facts", "basis", "modes"] {
            assert!(!text.contains(&format!("\"{field}\"")), "{field}: {text}");
        }
        let value = serde_json::to_value(&shape).unwrap();
        assert!(value["settings"][0].get("why").is_none());
        assert!(value["hooks"][0]["at"].get("name").is_none());
    }

    #[test]
    fn what_is_known_and_how_is_told_in_words() {
        let fact = Fact {
            about: "model".into(),
            value: None,
            basis: Basis::Unknown,
            from: "GROK_MODEL".into(),
            why: Some("a terminal has its own environment".into()),
            modes: vec![Mode::Interactive],
        };
        assert_eq!(
            serde_json::to_value(&fact).unwrap(),
            json!({"about": "model", "basis": "unknown", "from": "GROK_MODEL",
                   "why": "a terminal has its own environment", "modes": ["interactive"]})
        );
    }
}
