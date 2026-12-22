//! Tool sets: one MCP server shaped for one kind of client, at
//! `/mcp/<set>`, holding commands chosen from several areas and, if it
//! names them, three tools of its own that reach every other command. A
//! client such as ChatGPT pays for a dozen tools instead of every
//! command's, and loses none of them.
//!
//! The three exist only in a set: on the command line and on `/mcp`
//! every command is already its own verb or tool.
//!
//! - `swarm_search` finds commands by words, with what each does.
//! - `swarm_read` runs one that only reads, so a client need not ask the
//!   user first; it refuses one that changes anything.
//! - `swarm_change` runs one that changes something, and is marked as a tool
//!   that may destroy, so the client asks; it refuses one that only reads.
//!
//! A set without `swarm_change` changes nothing but through the tools it
//! names: `swarm_search` finds the writes among those, each with its own
//! tool to run it, and no other.
//!
//! Both run a command the way `tools/call` does: the same `node` check,
//! the command's own argument checks and errors, and a call-log line
//! naming the command. A command the node does not serve (its area turned
//! off) is not there to run.

use std::sync::Arc;

use crate::config::NodeSection;
use crate::{Command, Effect, Listing};
use ahjo_core::{Error, NodeId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A tool set as a binary lists it.
#[derive(Clone, Copy)]
pub struct ToolSet {
    /// Its path under `/mcp`; no area may have the name.
    pub name: &'static str,
    /// Its tools in order: commands by name, and any of [`SET_TOOLS`].
    pub tools: &'static [&'static str],
    /// What `initialize` tells a client, from the node's `[node]` settings
    /// (such as `brief`). Its first 512 characters stand on their own:
    /// ChatGPT may show no more.
    pub instructions: fn(&NodeSection) -> String,
    /// What `swarm_search` knows people call the commands' words.
    pub vocabulary: Vocabulary,
    /// An area whose upstream MCP server ([`super::Upstream`], from
    /// [`crate::Area::upstream`]) the set forwards: it lists that server's
    /// tools after its own, as the server lists them, and calls them
    /// through it. The set leaves the area's own commands: it names none of
    /// them, and `swarm_search`, `swarm_read` and `swarm_change` do not find
    /// or run them.
    pub forward: Option<&'static str>,
    /// The changes `swarm_change` runs, by command name, if the set names
    /// it: `None` runs every change the set reaches, a list only those.
    /// `swarm_search` finds the others without a tool to run them, and
    /// `swarm_change` refuses them, so a chat reaches only the reviewed
    /// list however it is asked.
    pub changes: Option<&'static [&'static str]>,
    /// The tools whose every call through the connectors' door the user is
    /// told of at once, such as launching or steering an agent. Any other
    /// change there is only recorded (`connector-calls.jsonl`).
    pub alerts: &'static [&'static str],
    /// Marks the arguments of a call through the connectors' door before it
    /// runs, so what a chat sends an agent says where it came from: the
    /// binary decides which tool and which argument ([`Arrival`]).
    pub mark: Option<fn(&Arrival, &mut Value)>,
    /// Names its tools had before. A client such as ChatGPT keeps the tool
    /// list it last loaded, so it calls a renamed tool by its old name until
    /// its user refreshes it: the old name is answered as the new one, and
    /// is not listed.
    pub renamed: &'static [Renamed],
    /// The clients known to call through the connectors' door ([`Client`]).
    pub clients: &'static [Client],
}

/// A client of a connector, such as ChatGPT.
#[derive(Clone, Copy)]
pub struct Client {
    /// The product its User-Agent names, `openai-mcp`.
    pub product: &'static str,
    /// What people call it: who a change through it was made by
    /// ([`super::chat`]).
    pub name: &'static str,
    /// The copy of an answer its model is known to read. It is given only
    /// that one; a client of which it is not known gets both.
    pub reads: Option<Reads>,
}

/// The client of `clients` whose User-Agent names `product`.
pub(super) fn client(clients: &'static [Client], product: &str) -> Option<&'static Client> {
    clients.iter().find(|client| client.product == product)
}

/// What a chat is called that called through `set` as `product`: its
/// client's name, or the connector's when the client is not known.
pub fn chat_name(clients: &'static [Client], product: &str, set: &str) -> String {
    match client(clients, product) {
        Some(client) => client.name.to_owned(),
        None => format!("a client of the {set} connector"),
    }
}

/// A successful answer goes out twice, as MCP asks: as JSON text and as
/// `structuredContent`. A client that puts both before its model pays for
/// the answer twice, so one known to read a certain copy is given that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reads {
    Text,
    Structured,
}

/// A tool that a set once listed under another name.
///
/// Its old name does not yet give an image as MCP image content through
/// `swarm_read` (`Mcp::answering` looks the command up by the name sent):
/// see to that before renaming a tool that answers one.
#[derive(Clone, Copy)]
pub struct Renamed {
    pub was: &'static str,
    /// One of the set's tools.
    pub now: &'static str,
    /// The day of the rename, `2026-12-07`.
    pub on: &'static str,
    /// The Bead that renamed it.
    pub issue: &'static str,
}

/// What the tool once called `name` is called now, if it was renamed.
pub(super) fn now_called(renamed: &[Renamed], name: &str) -> Option<&'static str> {
    let renamed = renamed.iter().find(|r| r.was == name)?;
    eprintln!(
        "ahjo: a client called {name}, which is {} since {} ({})",
        renamed.now, renamed.on, renamed.issue
    );
    Some(renamed.now)
}

/// A call through the connectors' door, as [`ToolSet::mark`] is told of it.
pub struct Arrival<'a> {
    /// The tool called.
    pub tool: &'a str,
    /// The set it was called through.
    pub set: &'a str,
    /// The product the client's User-Agent names (`openai-mcp`), or `-`.
    pub product: &'a str,
    /// When, in the node's local time.
    pub at: jiff::Zoned,
    /// The call's id in the record (`connector-calls.jsonl`).
    pub id: &'a str,
}

impl ToolSet {
    /// Whether the set leaves the area `name` to the server it forwards
    /// ([`ToolSet::forward`]).
    pub fn leaves(&self, name: &str) -> bool {
        self.forward == Some(name)
    }
}

pub const SEARCH: &str = "swarm_search";
pub const READ: &str = "swarm_read";
pub const CHANGE: &str = "swarm_change";

/// The tools a set may name that are not commands.
pub const SET_TOOLS: &[&str] = &[SEARCH, READ, CHANGE];

/// Words a binary teaches `swarm_search`: each pair is a word people use
/// and the word Swarm's command names use for it (`ticket`, `issue`). A
/// word may stand for several (`agent` is a session and a saved agent); a
/// phrase of several words matches as a whole (`hand off`).
pub type Vocabulary = &'static [(&'static str, &'static str)];

/// Refuses sets that share a name with each other, an area or the node's
/// own server, that leave an area no listing has or name a command of one
/// they leave, that name a tool no listing has, or name one twice, and an
/// old name ([`ToolSet::renamed`]) that is still a tool's or leads to none
/// of the set's.
pub fn check(sets: &[ToolSet], areas: &[Listing]) -> Result<(), Error> {
    let conflict = |message: String| Error::new("area_conflict", message);
    for (i, set) in sets.iter().enumerate() {
        if set.name == super::NODE
            || areas.iter().any(|a| a.name == set.name)
            || sets[..i].iter().any(|s| s.name == set.name)
        {
            return Err(conflict(format!(
                "the tool set {} has the name of another MCP server",
                set.name
            )));
        }
        if let Some(area) = set.forward
            && !areas.iter().any(|a| a.name == area)
        {
            return Err(conflict(format!(
                "the tool set {} forwards {area}, which is no area",
                set.name
            )));
        }
        for (at, tool) in set.tools.iter().enumerate() {
            if let Some(left) = areas
                .iter()
                .find(|a| set.leaves(a.name) && a.commands.contains(tool))
            {
                return Err(conflict(format!(
                    "the tool set {} names {tool}, but leaves {}",
                    set.name, left.name
                )));
            }
            let known = SET_TOOLS.contains(tool)
                || crate::own::COMMANDS.contains(tool)
                || areas.iter().any(|a| a.commands.contains(tool));
            if !known {
                return Err(conflict(format!(
                    "the tool set {} names {tool}, which no area lists",
                    set.name
                )));
            }
            if set.tools[..at].contains(tool) {
                return Err(conflict(format!(
                    "the tool set {} names {tool} twice",
                    set.name
                )));
            }
        }
        if let Some(changes) = set.changes {
            if !set.tools.contains(&CHANGE) {
                return Err(conflict(format!(
                    "the tool set {} lists changes but has no {CHANGE}",
                    set.name
                )));
            }
            for change in changes {
                let reached = crate::own::COMMANDS.contains(change)
                    || (areas.iter()).any(|a| !set.leaves(a.name) && a.commands.contains(change));
                if !reached {
                    return Err(conflict(format!(
                        "the tool set {} lets {CHANGE} run {change}, which none of its areas lists",
                        set.name
                    )));
                }
            }
        }
        for Renamed { was, now, .. } in set.renamed {
            let taken = SET_TOOLS.contains(was)
                || crate::own::COMMANDS.contains(was)
                || areas.iter().any(|a| a.commands.contains(was));
            if taken {
                return Err(conflict(format!(
                    "the tool set {} says {was} was renamed, but it is a tool",
                    set.name
                )));
            }
            if !set.tools.contains(now) {
                return Err(conflict(format!(
                    "the tool set {} says {was} became {now}, which it does not name",
                    set.name
                )));
            }
        }
    }
    Ok(())
}

/// Find the Swarm command for what you want done, in your own words (e.g. "close a bug", "what needs my attention"), or by its exact name. Each match says why it matched, what it does, its arguments and whether to run it with swarm_read or swarm_change.
#[derive(Deserialize, JsonSchema)]
struct SearchCommands {
    /// What you want to do, in plain words, or a command's exact name. Omit to list the areas and their commands.
    query: Option<String>,
    /// Only commands that read (run with swarm_read) or that change something (swarm_change).
    effect: Option<SearchEffect>,
    /// Only one area's commands, by its noun, e.g. issue, session, file, relay, run, scheduled, service.
    area: Option<String>,
    /// Full adds each match's input schema. Defaults to brief, which gives a one-line argument summary.
    detail: Option<SearchDetail>,
    /// The next_cursor of the previous answer, to see more matches.
    cursor: Option<String>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum SearchEffect {
    Read,
    Change,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum SearchDetail {
    Brief,
    Full,
}

#[derive(Serialize, JsonSchema)]
struct CommandsFound {
    /// Best first.
    commands: Vec<CommandMatch>,
    /// The areas and their commands, when there was no query or nothing matched.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    areas: Vec<AreaCommands>,
    /// How many commands matched in all.
    total: usize,
    /// Pass as cursor to see the next matches; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

#[derive(Serialize, JsonSchema)]
struct CommandMatch {
    name: &'static str,
    /// reads, writes, sets or destroys.
    does: &'static str,
    /// swarm_read, swarm_change, or the tool of its own name. Absent for a
    /// change this connector does not run: hand that work to an agent with
    /// session_launch, or leave it to the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    run_with: Option<&'static str>,
    description: String,
    /// Its arguments in one line: required ones first, optional ones with ?, choices with |.
    arguments: String,
    /// Which of your words matched which part of the command.
    why: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_schema: Option<Value>,
}

#[derive(Serialize, JsonSchema)]
struct AreaCommands {
    area: &'static str,
    commands: Vec<&'static str>,
}

#[derive(Deserialize, JsonSchema)]
struct Relay {
    /// The command's name, as swarm_search gives it, e.g. run_show.
    command: String,
    /// Its arguments by name, as swarm_search's arguments line or full detail lists them.
    arguments: Option<Map<String, Value>>,
}

/// Run a Swarm command that only reads, as swarm_search names it. Use swarm_change for commands that change something.
#[derive(Deserialize, JsonSchema)]
struct ReadCommand {
    #[serde(flatten)]
    relay: Relay,
}

/// Run a Swarm command that changes something, as swarm_search names it. Use swarm_read for commands that only read.
#[derive(Deserialize, JsonSchema)]
struct ChangeCommand {
    #[serde(flatten)]
    relay: Relay,
}

/// How a set runs what changes something: through `swarm_change`, or only
/// through the tools it names.
#[derive(Clone, Copy)]
pub(super) struct Runs {
    change: bool,
    changes: Option<&'static [&'static str]>,
    direct: &'static [&'static str],
}

impl Runs {
    pub(super) fn of(set: &ToolSet) -> Runs {
        Runs {
            change: set.tools.contains(&CHANGE),
            changes: set.changes,
            direct: set.tools,
        }
    }

    /// Whether `swarm_change` runs the change `name` here.
    fn changes(self, name: &str) -> bool {
        self.change && self.changes.is_none_or(|c| c.contains(&name))
    }

    /// The tool that runs `command` here, if any does: its own first.
    fn with(self, command: &Command) -> Option<&'static str> {
        if command.effect.reads() {
            Some(READ)
        } else if let Some(&own) = self.direct.iter().find(|&&t| t == command.name) {
            Some(own)
        } else if self.changes(command.name) {
            Some(CHANGE)
        } else {
            None
        }
    }
}

/// The set's own tool, if the name is one of its relays or its search.
pub(super) fn own(
    name: &str,
    every: &Arc<[Command]>,
    node: &NodeId,
    vocabulary: Vocabulary,
    runs: Runs,
    renamed: &'static [Renamed],
    once: &Arc<super::once::Once>,
) -> Option<Command> {
    let (every, node, once) = (every.clone(), node.clone(), once.clone());
    Some(match name {
        SEARCH => Command::typed(SEARCH, Effect::Reads, move |args: SearchCommands| {
            let found = find(&every, vocabulary, runs, args);
            async move { found }
        }),
        READ => Command::typed(READ, Effect::Reads, move |args: ReadCommand| {
            let (every, node, once) = (every.clone(), node.clone(), once.clone());
            async move { run(&every, &node, &once, runs, renamed, true, args.relay).await }
        }),
        CHANGE => Command::typed(CHANGE, Effect::Destroys, move |args: ChangeCommand| {
            let (every, node, once) = (every.clone(), node.clone(), once.clone());
            async move { run(&every, &node, &once, runs, renamed, false, args.relay).await }
        }),
        _ => return None,
    })
}

/// Run the named command as tools/call would, if its effect matches the
/// relay. A key given to `swarm_change` itself is kept by the call that
/// runs it ([`super::once`]); one among the arguments, by this.
async fn run(
    every: &[Command],
    node: &NodeId,
    once: &super::once::Once,
    runs: Runs,
    renamed: &[Renamed],
    reads: bool,
    args: Relay,
) -> Result<Map<String, Value>, Error> {
    let name = args.command.as_str();
    let name = now_called(renamed, name).unwrap_or(name);
    let command = every.iter().find(|c| c.name == name).ok_or_else(|| {
        Error::new(
            "unknown_command",
            format!("no command {name} on this node; swarm_search finds them"),
        )
    })?;
    match (reads, command.effect.reads()) {
        (true, false) => {
            let what = if command.effect == Effect::Destroys {
                "deletes or overwrites"
            } else {
                "changes"
            };
            return Err(Error::new(
                "not_read_only",
                match runs.with(command) {
                    Some(tool) => format!("{name} {what} something: run it with {tool}"),
                    None => format!(
                        "{name} {what} something, which this connector does not do: \
                         hand the work to an agent with session_launch, or leave it to the user"
                    ),
                },
            ));
        }
        (false, false) if !runs.changes(name) => {
            return Err(Error::new(
                "not_offered",
                match runs.with(command) {
                    Some(tool) => format!("{name} has its own tool here: run it with {tool}"),
                    None => format!(
                        "{name} is not among the changes this connector runs: \
                         hand the work to an agent with session_launch, or leave it to the user"
                    ),
                },
            ));
        }
        (false, true) => {
            return Err(Error::new(
                "read_only",
                format!("{name} only reads: run it with swarm_read, which needs no confirmation"),
            ));
        }
        _ => {}
    }
    let mut inner = Value::Object(args.arguments.unwrap_or_default());
    super::target(node, &mut inner)?;
    let outcome = once.run(command, inner, |args| (command.call)(args)).await;
    super::call_log::relayed(
        if reads { READ } else { CHANGE },
        name,
        node.as_str(),
        if outcome.is_ok() { "ok" } else { "failed" },
    );
    outcome.map(|value| match value {
        Value::Object(fields) => fields,
        // MCP structured results are objects. Preserve the command's value inside one.
        other => Map::from_iter([("result".into(), other)]),
    })
}

/// How many matches one `swarm_search` answer gives at most.
const PAGE: usize = 8;

/// Words that say nothing about which command is meant.
const FILLER: &[&str] = &[
    "a", "an", "the", "to", "of", "for", "in", "on", "at", "by", "with", "and", "or", "is", "are",
    "be", "my", "me", "i", "it", "its", "this", "that", "what", "which", "how", "do", "does",
    "can", "could", "please", "from", "into", "about", "some", "any", "there", "their", "them",
    "we", "our", "you", "your", "so", "as", "up", "want", "wants", "should", "would", "did",
];

/// One word or phrase of a query and the command words it stands for.
struct Term {
    said: String,
    means: Vec<&'static str>,
    /// The word itself, matched by its stem.
    word: Option<String>,
}

/// `swarm_search`: a command by its exact name; else the commands whose
/// noun, verb or description holds the query's words or what the
/// vocabulary says they mean, best first, a page at a time; else the
/// areas and their commands, so a caller always has a next step.
fn find(
    every: &[Command],
    vocabulary: Vocabulary,
    runs: Runs,
    args: SearchCommands,
) -> Result<CommandsFound, Error> {
    let offset = match args.cursor.as_deref() {
        None => 0,
        Some(cursor) => cursor.parse::<usize>().map_err(|_| {
            Error::new(
                "invalid_argument",
                format!("cursor {cursor} is not one swarm_search gave; ask again without it"),
            )
        })?,
    };
    let full = matches!(args.detail, Some(SearchDetail::Full));
    let area = args.area.as_deref().map(|a| a.trim().to_lowercase());
    let candidates: Vec<&Command> = every
        .iter()
        .filter(|c| {
            !c.unsearched
                && args
                    .effect
                    .is_none_or(|e| (e == SearchEffect::Read) == c.effect.reads())
                && area.as_deref().is_none_or(|area| noun(c.name) == area)
        })
        .collect();
    let query = args
        .query
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    // A command's exact name, as `issue_edit`, `issue edit` or `issue-edit`.
    let exact = query.replace([' ', '-'], "_");
    if let Some(command) = candidates.iter().find(|c| c.name == exact) {
        return Ok(CommandsFound {
            commands: vec![matched(command, runs, "its name".into(), true)],
            areas: Vec::new(),
            total: 1,
            next_cursor: None,
            hint: None,
        });
    }
    let terms = terms(&query, vocabulary);
    // How many matches are near the best; the first page shows only those.
    let mut strong = usize::MAX;
    let ranked: Vec<(&Command, String)> = if terms.is_empty() {
        if area.is_none() && args.effect.is_none() {
            return Ok(CommandsFound {
                commands: Vec::new(),
                areas: areas(&candidates),
                total: 0,
                next_cursor: None,
                hint: Some(
                    "Ask again with what you want done in plain words, or with area, to see \
                     what each command does and how to run it."
                        .into(),
                ),
            });
        }
        let why = match &area {
            Some(area) => format!("in the {area} area"),
            None => "its effect".to_owned(),
        };
        candidates.iter().map(|c| (*c, why.clone())).collect()
    } else {
        // A word that names few commands says more than one that names
        // many: `screenshot` over `agent`.
        let weights: Vec<f64> = terms
            .iter()
            .map(|term| {
                let named = candidates
                    .iter()
                    .filter(|c| hit(c, term).is_some())
                    .count()
                    .max(1);
                1.0 + (candidates.len().max(1) as f64 / named as f64).ln()
            })
            .collect();
        let mut scored: Vec<(f64, usize, &Command, String)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(at, command)| {
                let (score, why) = score(command, &terms, &weights);
                (score > 0.0).then(|| (score, at, *command, why.join(", ")))
            })
            .collect();
        // Of two that match equally well, the one whose name says less that
        // was not asked for. Scores are compared rounded: what rounding error
        // leaves between equal sums is no order.
        let near = |score: f64| (score * 1e6).round();
        scored.sort_by(|a, b| {
            near(b.0)
                .total_cmp(&near(a.0))
                .then_with(|| {
                    a.2.name
                        .split('_')
                        .count()
                        .cmp(&b.2.name.split('_').count())
                })
                .then(a.1.cmp(&b.1))
        });
        // A match much weaker than the best is noise on the first page:
        // once a noun and a verb matched, the noun alone is not enough.
        // It is still a match, on the pages after.
        if let Some(best) = scored.first().map(|s| s.0) {
            strong = scored.iter().filter(|s| s.0 * 3.0 >= best * 2.0).count();
        }
        scored.into_iter().map(|(_, _, c, why)| (c, why)).collect()
    };
    if ranked.is_empty() {
        let within = match &area {
            Some(area) if candidates.is_empty() => {
                format!(" There is no area {area}: these are the ones there are.")
            }
            _ => String::new(),
        };
        return Ok(CommandsFound {
            commands: Vec::new(),
            areas: areas(&every.iter().collect::<Vec<_>>()),
            total: 0,
            next_cursor: None,
            hint: Some(format!(
                "No command matched \"{query}\".{within} Ask again with another word for it, \
                 an area's name from this list, or a command's exact name."
            )),
        });
    }
    let total = ranked.len();
    if offset > total {
        return Err(Error::new(
            "invalid_argument",
            format!("cursor {offset} is past the {total} matches; ask again without it"),
        ));
    }
    let page = if offset == 0 { PAGE.min(strong) } else { PAGE };
    let commands: Vec<CommandMatch> = ranked
        .into_iter()
        .skip(offset)
        .take(page)
        .map(|(command, why)| matched(command, runs, why, full))
        .collect();
    let next = offset + commands.len();
    Ok(CommandsFound {
        commands,
        areas: Vec::new(),
        total,
        next_cursor: (next < total).then(|| next.to_string()),
        hint: (offset == 0 && strong < PAGE.min(total))
            .then(|| "Weaker matches follow under next_cursor.".to_owned()),
    })
}

fn matched(command: &Command, runs: Runs, why: String, full: bool) -> CommandMatch {
    let mut schema = (command.schema)();
    super::once::offer(command, &mut schema);
    CommandMatch {
        name: command.name,
        does: command.effect.word(),
        run_with: runs.with(command),
        description: command.description.to_string(),
        arguments: arguments(&schema),
        why,
        input_schema: full.then_some(schema),
    }
}

/// The areas, by the noun their commands start with, in the node's order.
fn areas(commands: &[&Command]) -> Vec<AreaCommands> {
    let mut areas: Vec<AreaCommands> = Vec::new();
    for command in commands {
        let area = noun(command.name);
        match areas.iter_mut().find(|a| a.area == area) {
            Some(found) => found.commands.push(command.name),
            None => areas.push(AreaCommands {
                area,
                commands: vec![command.name],
            }),
        }
    }
    areas
}

/// The noun a command's name starts with: `issue` of `issue_edit`.
fn noun(name: &'static str) -> &'static str {
    name.split('_').next().unwrap_or(name)
}

/// How well `command` answers `terms`, each weighed as given; and which
/// word matched where.
fn score(command: &Command, terms: &[Term], weights: &[f64]) -> (f64, Vec<String>) {
    let mut total = 0.0;
    let mut why = Vec::new();
    for (term, weight) in terms.iter().zip(weights) {
        let Some((points, part)) = hit(command, term) else {
            continue;
        };
        total += points as f64 * weight;
        why.push(if part == term.said {
            part
        } else {
            format!("{} → {part}", term.said)
        });
    }
    (total, why)
}

/// Where `term` meets `command`, best first: a noun (the name's first
/// word, or the thing a longer name ends with, as `quota` of
/// `harness_show_quota`) counts 4, the verb 3, another word of the name 2,
/// a word of its description 1.
fn hit(command: &Command, term: &Term) -> Option<(usize, String)> {
    let matches = |word: &str| {
        term.means.iter().any(|m| same(m, word))
            || term.word.as_deref().is_some_and(|said| same(said, word))
    };
    let words: Vec<&str> = command.name.split('_').collect();
    let object = (words.len() > 2).then(|| words[words.len() - 1]);
    if let Some(noun) = std::iter::once(words[0]).chain(object).find(|w| matches(w)) {
        return Some((4, noun.to_owned()));
    }
    // The verb is the name's second word; one further in (`launch` in
    // session_list_launch_flags) qualifies the object and counts for less.
    if let Some(at) = words.iter().skip(1).position(|w| matches(w)) {
        return Some((if at == 0 { 3 } else { 2 }, words[1 + at].to_owned()));
    }
    let description = command.description.to_lowercase();
    description
        .split(|c: char| !c.is_alphanumeric())
        .find(|w| !w.is_empty() && matches(w))
        .map(|word| (1, format!("\"{word}\" in its description")))
}

/// The query's terms: the vocabulary's phrases it holds, then each other
/// word that says something, with what the vocabulary says it means.
fn terms(query: &str, vocabulary: Vocabulary) -> Vec<Term> {
    let words: Vec<&str> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut rest = format!(" {} ", words.join(" "));
    let mut terms: Vec<Term> = Vec::new();
    for (said, means) in vocabulary.iter().filter(|(said, _)| said.contains(' ')) {
        let phrase = format!(" {said} ");
        if rest.contains(&phrase) || terms.iter().any(|t| t.said == *said) {
            rest = rest.replace(&phrase, " ");
            match terms.iter_mut().find(|t| t.said == *said) {
                Some(term) => term.means.push(means),
                None => terms.push(Term {
                    said: (*said).to_owned(),
                    means: vec![means],
                    word: None,
                }),
            }
        }
    }
    let left: Vec<&str> = rest.split_whitespace().collect();
    let saying: Vec<&str> = left
        .iter()
        .copied()
        // One letter says nothing: the s of "agent's".
        .filter(|w| w.len() > 1 && !FILLER.contains(w))
        .collect();
    // A query of filler words alone still means something.
    let saying = if saying.is_empty() && terms.is_empty() {
        left
    } else {
        saying
    };
    for word in saying {
        let means = vocabulary
            .iter()
            .filter(|(said, _)| !said.contains(' ') && same(said, word))
            .map(|(_, means)| *means)
            .collect();
        terms.push(Term {
            said: word.to_owned(),
            means,
            word: Some(word.to_owned()),
        });
    }
    terms
}

/// Whether two words are one word in another form: `tickets`, `ticket`;
/// `scheduled`, `schedule`; `running`, `run`.
fn same(a: &str, b: &str) -> bool {
    a == b || stem(a) == stem(b)
}

fn stem(word: &str) -> String {
    let mut stem = word.to_owned();
    for (suffix, with) in [("ies", "y"), ("ing", ""), ("ed", ""), ("es", ""), ("s", "")] {
        // The s of status, process and analysis is the word's own.
        let own = suffix == "s" && ["us", "ss", "is"].iter().any(|end| stem.ends_with(end));
        if !own && stem.len() > suffix.len() + 2 && stem.ends_with(suffix) {
            stem.truncate(stem.len() - suffix.len());
            stem.push_str(with);
            break;
        }
    }
    // `runn` of running, `stopp` of stopped.
    let bytes = stem.as_bytes();
    if bytes.len() > 3 && bytes[bytes.len() - 1] == bytes[bytes.len() - 2] {
        stem.pop();
    }
    if stem.len() > 3 && stem.ends_with('e') {
        stem.pop();
    }
    stem
}

/// A command's arguments in one line: required ones first, optional ones
/// marked `?`, a few choices as `=a|b`.
fn arguments(schema: &Value) -> String {
    let Some(properties) = schema["properties"].as_object().filter(|p| !p.is_empty()) else {
        return "none".to_owned();
    };
    let required: Vec<&str> = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut names: Vec<&String> = properties.keys().collect();
    names.sort_by_key(|name| !required.contains(&name.as_str()));
    names
        .into_iter()
        .map(|name| {
            let mut part = name.clone();
            if !required.contains(&name.as_str()) {
                part.push('?');
            }
            let choices = choices(&properties[name]);
            if !choices.is_empty() && choices.len() <= 8 {
                part.push('=');
                part.push_str(&choices.join("|"));
            }
            part
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The string values a schema allows, if it lists them.
fn choices(schema: &Value) -> Vec<String> {
    let mut found: Vec<String> = schema["enum"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if let Some(value) = schema["const"].as_str() {
        found.push(value.to_owned());
    }
    for key in ["anyOf", "oneOf"] {
        for branch in schema[key].as_array().into_iter().flatten() {
            found.extend(choices(branch));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn command(name: &'static str, effect: Effect, description: &'static str) -> Command {
        #[derive(Deserialize, JsonSchema)]
        struct Empty {}

        let mut command = Command::typed(name, effect, |_: Empty| async { Ok(json!({})) });
        command.description = description.into();
        command
    }

    const ALL: Runs = Runs {
        change: true,
        changes: None,
        direct: &[],
    };

    const WORDS: Vocabulary = &[
        ("ticket", "issue"),
        ("close", "edit"),
        ("hand off", "launch"),
    ];

    fn search(every: &[Command], args: Value) -> Value {
        json!(find(every, WORDS, ALL, serde_json::from_value(args).unwrap()).unwrap())
    }

    fn names(found: &Value) -> Vec<&str> {
        found["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect()
    }

    fn every() -> Vec<Command> {
        vec![
            command("run_show", Effect::Reads, "Read a run and its gates."),
            command(
                "run_approve",
                Effect::Writes,
                "Approve a pending user gate.",
            ),
            command("relay_list", Effect::Reads, "List the relays."),
            command("issue_list", Effect::Reads, "List issues."),
            command("issue_edit", Effect::Sets, "Change an issue's fields."),
            command(
                "session_launch",
                Effect::Writes,
                "Start an agent on a brief.",
            ),
        ]
    }

    /// Of two commands a query matches equally well, the one whose name
    /// says less besides comes first, wherever each is listed.
    #[test]
    fn a_tie_goes_to_the_name_that_says_less_besides() {
        let every = [
            command(
                "relay_list_repositories",
                Effect::Reads,
                "Where its runs work.",
            ),
            command("run_list", Effect::Reads, "Those of a relay."),
        ];
        let found = search(&every, json!({ "query": "list relay runs" }));
        assert_eq!(names(&found), ["run_list", "relay_list_repositories"]);
    }

    /// A command left unsearched is not found, by its words or its name.
    #[test]
    fn an_unsearched_command_is_not_found() {
        let mut every = every();
        every.push(
            command("run_list_capabilities", Effect::Reads, "What runs can do.").unsearched(),
        );
        for query in ["run capabilities", "run_list_capabilities"] {
            let found = search(&every, json!({ "query": query }));
            assert!(!names(&found).contains(&"run_list_capabilities"), "{found}");
        }
    }

    #[test]
    fn commands_are_found_by_noun_and_verb_and_say_why() {
        let every = every();
        let found = search(&every, json!({ "query": "approve a run" }));
        assert_eq!(names(&found), ["run_approve"], "{found}");
        assert_eq!(found["commands"][0]["run_with"], "swarm_change");
        assert_eq!(found["commands"][0]["why"], "approve, run");
        assert!(found["commands"][0].get("input_schema").is_none());
        // A change that would happen again on a repeat says it takes a key.
        assert_eq!(found["commands"][0]["arguments"], "idempotency_key?");
        // The weaker match, the run alone, is on the next page.
        assert_eq!(found["total"], 2, "{found}");
        let rest = search(
            &every,
            json!({ "query": "approve a run", "cursor": found["next_cursor"] }),
        );
        assert_eq!(names(&rest), ["run_show"], "{rest}");

        // The vocabulary's words, a phrase among them, and word forms.
        let found = search(&every, json!({ "query": "close the tickets" }));
        assert_eq!(names(&found), ["issue_edit"], "{found}");
        assert_eq!(found["commands"][0]["why"], "close → edit, tickets → issue");
        let found = search(&every, json!({ "query": "hand off work" }));
        assert_eq!(names(&found)[0], "session_launch", "{found}");

        let full = search(&every, json!({ "query": "relays", "detail": "full" }));
        assert_eq!(names(&full), ["relay_list"]);
        assert_eq!(full["commands"][0]["input_schema"]["type"], "object");
        assert!(serde_json::from_value::<SearchCommands>(json!({ "detail": "most" })).is_err());
    }

    #[test]
    fn an_exact_name_is_looked_up_with_its_schema() {
        for query in ["issue_edit", "issue edit", "Issue-Edit"] {
            let found = search(&every(), json!({ "query": query }));
            assert_eq!(names(&found), ["issue_edit"], "{query}");
            assert_eq!(found["commands"][0]["input_schema"]["type"], "object");
        }
    }

    #[test]
    fn filters_narrow_by_effect_and_area() {
        let every = every();
        let reads = search(&every, json!({ "query": "issue", "effect": "read" }));
        assert_eq!(names(&reads), ["issue_list"]);
        let area = search(&every, json!({ "area": "run" }));
        assert_eq!(names(&area), ["run_show", "run_approve"]);
        assert_eq!(area["commands"][0]["why"], "in the run area");
    }

    #[test]
    fn nothing_found_lists_the_areas_with_a_next_step() {
        let every = every();
        for query in [json!({}), json!({ "query": "make coffee" })] {
            let found = search(&every, query);
            assert_eq!(found["commands"], json!([]));
            assert_eq!(found["areas"][0]["area"], "run");
            assert_eq!(
                found["areas"][0]["commands"],
                json!(["run_show", "run_approve"])
            );
            assert!(found["hint"].as_str().unwrap().contains("Ask again"));
        }
        let nowhere = search(&every, json!({ "query": "list", "area": "lamp" }));
        assert!(
            nowhere["hint"]
                .as_str()
                .unwrap()
                .contains("There is no area lamp")
        );
    }

    #[test]
    fn pages_hold_every_match_once() {
        let every: Vec<Command> = (0..20)
            .map(|i| {
                let name: &'static str = Box::leak(format!("lamp_list{i}").into_boxed_str());
                command(name, Effect::Reads, "List lamps.")
            })
            .collect();
        let mut seen = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut args = json!({ "query": "lamps" });
            if let Some(cursor) = &cursor {
                args["cursor"] = json!(cursor);
            }
            let found = search(&every, args);
            assert_eq!(found["total"], 20);
            seen.extend(names(&found).into_iter().map(str::to_owned));
            match found.get("next_cursor") {
                Some(next) => cursor = Some(next.as_str().unwrap().to_owned()),
                None => break,
            }
        }
        let expected: Vec<String> = (0..20).map(|i| format!("lamp_list{i}")).collect();
        assert_eq!(seen, expected);
        let wrong = find(
            &every,
            WORDS,
            ALL,
            serde_json::from_value(json!({ "query": "lamps", "cursor": "x" })).unwrap(),
        );
        assert_eq!(wrong.err().unwrap().code, "invalid_argument");
    }

    #[test]
    fn word_forms_meet() {
        for (a, b) in [
            ("tickets", "ticket"),
            ("scheduled", "schedule"),
            ("running", "run"),
            ("stopped", "stop"),
            ("issues", "issue"),
            ("replies", "reply"),
            ("statuses", "status"),
            ("processes", "process"),
        ] {
            assert!(same(a, b), "{a} {b}");
        }
        assert!(!same("run", "relay"));
    }

    #[test]
    fn arguments_read_in_one_line() {
        let schema = json!({
            "type": "object",
            "properties": {
                "title": { "type": "string" },
                "kind": { "enum": ["bug", "task"] },
                "ref": { "type": "string" },
            },
            "required": ["ref"],
        });
        assert_eq!(arguments(&schema), "ref, title?, kind?=bug|task");
    }
}
