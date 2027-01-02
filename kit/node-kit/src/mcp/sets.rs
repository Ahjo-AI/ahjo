//! Tool sets: one MCP server shaped for one kind of client, at
//! `/mcp/<set>`, holding commands chosen from several areas and, if it
//! names them, three tools of its own that reach every other command. A
//! client such as ChatGPT pays for a dozen tools instead of every
//! command's, and loses none of them.
//!
//! The three exist only in a set: on the command line and on `/mcp`
//! every command is already its own verb or tool.
//!
//! - `command_search` finds commands by words, with what each does.
//! - `command_read` runs one that only reads, so a client need not ask the
//!   user first; it refuses one that changes anything.
//! - `command_change` runs one that changes something, and is marked as a tool
//!   that may destroy, so the client can ask; it refuses one that only reads.
//!
//! A set without `command_change` changes nothing but through the tools it
//! names: `command_search` finds the writes among those, each with its own
//! tool to run it, and no other.
//!
//! In a set that forwards other servers ([`ToolSet::forward`]) the three find
//! and run those servers' tools too, from the list each gives, by its own hints
//! of what each does.
//!
//! Both run a command the way `tools/call` does: the same `node` check,
//! the command's own argument checks and errors, and a call-log line
//! naming the command. A command the node does not serve (its area turned
//! off) is not there to run.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::once::Once;
use super::upstream::{Answer, Listed, Upstream};
use crate::closed::{Closed, refusal};
use crate::config::NodeSection;
use crate::{Command, Effect, Listing};
use ahjo_core::{Error, NodeId};
use futures_util::StreamExt;
use futures_util::future::join_all;
use futures_util::stream::FuturesUnordered;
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
    /// Commands it answers as tools of its own and does not list. A client
    /// keeps the tool list it last loaded, so one taken off the list goes on
    /// being called by name; a client that reads the list anew finds it with
    /// `command_search`.
    pub unlisted: &'static [&'static str],
    /// What `initialize` tells a client, from the node's `[node]` settings
    /// (such as `brief`). Its first 512 characters stand on their own:
    /// ChatGPT may show no more.
    pub instructions: fn(&NodeSection) -> String,
    /// What `command_search` knows people call the commands' words.
    pub vocabulary: Vocabulary,
    /// The areas whose own MCP servers the set forwards.
    pub forward: &'static [Forward],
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

/// An area whose upstream MCP server ([`super::Upstream`], from
/// [`crate::Area::upstream`]) a set forwards: it lists that server's tools
/// after its own, as the server lists them, and calls them through it. The
/// set leaves the area's own commands: it names none of them, and
/// `command_search`, `command_read` and `command_change` find and run the
/// server's tools in their place.
#[derive(Clone, Copy)]
pub struct Forward {
    pub area: &'static str,
    /// Which of the server's tools the set lists, by name or by an old name
    /// the server says still answers; `None` lists all. `command_search`
    /// finds the others, and each still answers to its name.
    pub lists: Option<&'static [&'static str]>,
}

/// A server a set forwards, as the node reaches it.
#[derive(Clone)]
pub(super) struct Forwarded {
    pub upstream: Arc<Upstream>,
    /// What its tools are found under.
    pub area: &'static str,
    /// [`Forward::lists`].
    pub lists: Option<&'static [&'static str]>,
}

/// The server of `servers` that has a tool called `name`, with the tools it
/// lists: the first to say so, so that one which does not answer holds up no
/// other's. An error only when none has it and some did not say.
pub(super) async fn serving(
    servers: &[Forwarded],
    name: &str,
) -> Result<Option<(Arc<Upstream>, Listed)>, Error> {
    let mut asked: FuturesUnordered<_> = (servers.iter())
        .map(|server| async { (&server.upstream, server.upstream.tools().await) })
        .collect();
    let mut silent: Option<Error> = None;
    while let Some((upstream, listed)) = asked.next().await {
        match listed {
            Ok(tools) if tools.tool(name).is_some() => {
                return Ok(Some((upstream.clone(), tools)));
            }
            Ok(_) => {}
            Err(error) => {
                silent = Some(match silent {
                    Some(other) => {
                        let both = format!("{}; {}", other.message, error.message);
                        Error::new(other.code, both)
                    }
                    None => error,
                });
            }
        }
    }
    silent.map_or(Ok(None), Err)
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

/// The names of the chats Ahjo knows, as their changes are signed.
pub const CHATS: &[&str] = &["ChatGPT", "Claude", "Grok", "Muse"];

/// Whether [`chat_name`] gives `name` to a chat.
pub fn is_chat_name(name: &str) -> bool {
    let nameless =
        || (name.strip_prefix("a client of the ")).is_some_and(|rest| rest.ends_with(" connector"));
    CHATS.contains(&name) || nameless()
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
    /// Whether the set leaves the area `name` to the server of it that it
    /// forwards ([`ToolSet::forward`]).
    pub fn leaves(&self, name: &str) -> bool {
        self.forward.iter().any(|forward| forward.area == name)
    }
}

pub const SEARCH: &str = "command_search";
pub const READ: &str = "command_read";
pub const CHANGE: &str = "command_change";

/// The tools a set may name that are not commands.
pub const SET_TOOLS: &[&str] = &[SEARCH, READ, CHANGE];

/// Words a binary teaches `command_search`: each pair is a word people use
/// and the word Swarm's command names use for it (`ticket`, `issue`). A
/// word may stand for several (`agent` is a session and a saved agent); a
/// phrase of several words matches as a whole (`hand off`). A meaning that is
/// a command's whole name holds for that command alone (`close` is
/// `issue_edit` for an issue and `session_delete` for a session).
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
        let is_area = |area: &str| areas.iter().any(|a| a.name == area);
        if let Some(Forward { area, .. }) = set.forward.iter().find(|f| !is_area(f.area)) {
            return Err(conflict(format!(
                "the tool set {} forwards {area}, which is no area",
                set.name
            )));
        }
        let named: Vec<&str> = [set.tools, set.unlisted].concat();
        for (at, tool) in named.iter().enumerate() {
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
            if named[..at].contains(tool) {
                return Err(conflict(format!(
                    "the tool set {} names {tool} twice",
                    set.name
                )));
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
            if !named.contains(now) {
                return Err(conflict(format!(
                    "the tool set {} says {was} became {now}, which it does not name",
                    set.name
                )));
            }
        }
    }
    Ok(())
}

/// Find a command by what you want done, in your own words (e.g. "close a bug"), or by its exact name, which also gives its input schema. Finds Swarm's commands and the brain's tools, each with its arguments and the tool that runs it.
#[derive(Deserialize, JsonSchema)]
struct SearchCommands {
    /// What you want to do, in plain words, or a command's exact name. Omit to list the areas.
    query: Option<String>,
    /// Only commands that read (run with command_read) or that change something (command_change).
    effect: Option<SearchEffect>,
    /// Only one area's commands, by its noun, e.g. issue, session, file, relay, run, scheduled, service, brain.
    area: Option<String>,
    /// The next_cursor of the previous answer, to see more matches.
    cursor: Option<String>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum SearchEffect {
    Read,
    Change,
}

#[derive(Default, Serialize, JsonSchema)]
struct CommandsFound {
    /// Best first.
    commands: Vec<CommandMatch>,
    /// How many commands matched in all.
    total: usize,
    /// Commands with a name like your words, when nothing matched.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    near: Vec<String>,
    /// The areas, when there was no query or nothing matched. Pass one as area to see its commands.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    areas: Vec<String>,
    /// Pass as cursor to see the next matches; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

#[derive(Clone, Serialize, JsonSchema)]
struct CommandMatch {
    name: String,
    /// reads, writes, sets or destroys.
    does: &'static str,
    /// command_read, command_change, or the tool of its own name. Absent for a
    /// change this connector does not run: hand that work to an agent with
    /// session_launch, or leave it to the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    run_with: Option<String>,
    /// Cut short with … where it is long; the input schema then holds it whole.
    description: String,
    /// Its arguments in one line: required ones first, optional ones with ?, choices with |. Absent beside the input schema, which holds them.
    #[serde(skip_serializing_if = "Option::is_none")]
    arguments: Option<String>,
    /// Which of your words matched which part of the command.
    why: String,
    /// Given for a command asked for by its exact name, and for a clear match whose schema is short.
    #[serde(skip_serializing_if = "Option::is_none")]
    input_schema: Option<Value>,
}

#[derive(Deserialize, JsonSchema)]
struct Relay {
    /// The command's name, as command_search gives it, e.g. run_show.
    command: String,
    /// Its arguments by name, as command_search lists them.
    arguments: Option<Map<String, Value>>,
}

/// Run a command that only reads, as command_search names it. Use command_change for commands that change something.
#[derive(Deserialize, JsonSchema)]
struct ReadCommand {
    #[serde(flatten)]
    relay: Relay,
}

/// Run a command that changes something, as command_search names it. Use command_read for commands that only read.
#[derive(Deserialize, JsonSchema)]
struct ChangeCommand {
    #[serde(flatten)]
    relay: Relay,
}

/// How a set runs what changes something: through `command_change`, or only
/// through the tools it names.
#[derive(Clone, Copy)]
pub(super) struct Runs {
    change: bool,
    direct: &'static [&'static str],
}

impl Runs {
    pub(super) fn of(set: &ToolSet) -> Runs {
        Runs {
            change: set.tools.contains(&CHANGE),
            direct: set.tools,
        }
    }

    /// The tool that runs `command` here, if any does: its own first.
    fn with(self, command: &Command) -> Option<&'static str> {
        if command.effect.reads() {
            Some(READ)
        } else if let Some(&own) = self.direct.iter().find(|&&t| t == command.name) {
            Some(own)
        } else if self.change {
            Some(CHANGE)
        } else {
            None
        }
    }

    /// The tool that runs `name`, a tool of a forwarded server that does
    /// `effect`: a relay where the set has one for it, else its own.
    fn with_forwarded(self, name: &str, effect: Effect) -> &str {
        if effect.reads() && self.direct.contains(&READ) {
            READ
        } else if !effect.reads() && self.change {
            CHANGE
        } else {
            name
        }
    }
}

/// What a tool of a forwarded server does, by the hints it is listed with.
/// One that does not say it only reads is taken to change something, and one
/// that does not say otherwise to destroy, as MCP has it.
pub(super) fn effect(tool: &Value) -> Effect {
    let hints = &tool["annotations"];
    if hints["readOnlyHint"] == true {
        Effect::Reads
    } else if hints["destructiveHint"] != false {
        Effect::Destroys
    } else if hints["idempotentHint"] == true {
        Effect::Sets
    } else {
        Effect::Writes
    }
}

/// What the search and the two relays of a set reach, and how.
#[derive(Clone)]
pub(super) struct Relays {
    /// The commands of every area the set does not leave.
    pub every: Arc<[Command]>,
    /// The areas it would reach that are closed, whose commands say so.
    pub closed: Arc<[Closed]>,
    pub node: NodeId,
    pub vocabulary: Vocabulary,
    pub runs: Runs,
    pub renamed: &'static [Renamed],
    pub once: Arc<Once>,
    /// The servers whose tools the set forwards.
    pub forward: Vec<Forwarded>,
}

/// A call of a relay that may be for a tool of a forwarded server.
pub(super) struct Given {
    pub command: String,
}

impl Relays {
    /// The set's own tool, if the name is one of its relays or its search.
    pub(super) fn tool(&self, name: &str) -> Option<Command> {
        let relays = self.clone();
        Some(match name {
            SEARCH => Command::typed(SEARCH, Effect::Reads, move |args: SearchCommands| {
                let relays = relays.clone();
                async move { relays.search(args).await }
            }),
            READ => Command::typed(READ, Effect::Reads, move |args: ReadCommand| {
                let relays = relays.clone();
                async move { relays.run(READ, args.relay).await }
            }),
            CHANGE => Command::typed(CHANGE, Effect::Destroys, move |args: ChangeCommand| {
                let relays = relays.clone();
                async move { relays.run(CHANGE, args.relay).await }
            }),
            _ => return None,
        })
    }

    /// What `args`, those of `relay`, ask for, if that is no command of this node:
    /// a tool of a forwarded server, or nothing there is. Arguments the
    /// `relay` does not take are its own to refuse.
    pub(super) fn given(&self, relay: &str, args: &Value) -> Option<Given> {
        let fields = args.as_object()?;
        let taken = |field: &String| {
            ["command", "arguments"].contains(&&**field)
                || relay == CHANGE && field == super::once::KEY
        };
        let arguments = fields.get("arguments");
        if !fields.keys().all(taken) || arguments.is_some_and(|a| !a.is_object() && !a.is_null()) {
            return None;
        }
        let command = fields.get("command")?.as_str()?;
        let own = |name: &str| self.every.iter().any(|c| c.name == name);
        let was = self.renamed.iter().any(|r| r.was == command);
        (!own(command) && !was).then(|| Given {
            command: command.to_owned(),
        })
    }

    /// Whether `relay` runs `name`, a tool of a forwarded server that does
    /// `effect`; else why not.
    pub(super) fn admits(&self, relay: &str, name: &str, effect: Effect) -> Result<(), Error> {
        let with = self.runs.with_forwarded(name, effect);
        admits(relay, name, effect, Some(with))
    }

    /// Runs the tool of `upstream` that `args`, those of `relay`, name.
    /// The answer to a key is kept as [`run`](Relays::run)'s is; only one
    /// that went well, so that a failed change can be sent again.
    pub(super) async fn forwarded(
        &self,
        upstream: Arc<Upstream>,
        relay: &Command,
        given: Given,
        args: &Value,
    ) -> Result<Answer, Error> {
        let mut args = args.clone();
        // One among a read's arguments is the server's to refuse.
        if relay.name == CHANGE {
            super::once::hoist(&mut args)?;
        }
        // A retry by the tool's other name is the same call to its key.
        args["command"] = given.command.clone().into();
        // A refusal goes back as the server gave it, past the key's keeper,
        // which knows only what went well and what did not.
        let refusal = Arc::new(Mutex::new(None));
        let refused = refusal.clone();
        let run = move |args: Value| async move {
            let arguments = match args.get("arguments") {
                None | Some(Value::Null) => Value::Object(Map::new()),
                Some(arguments) => arguments.clone(),
            };
            match upstream.call(&given.command, arguments).await? {
                Answer::Result(result) if result["isError"] != true => Ok(result),
                other => {
                    let said = match &other {
                        Answer::Refused { message, .. } => message.clone(),
                        Answer::Result(result) => result["content"][0]["text"]
                            .as_str()
                            .unwrap_or("the tool answered an error")
                            .to_owned(),
                    };
                    *refused.lock().unwrap_or_else(|e| e.into_inner()) = Some(other);
                    Err(Error::new("refused", said))
                }
            }
        };
        let outcome = self.once.run(relay, args, run).await;
        let refusal = refusal.lock().unwrap_or_else(|e| e.into_inner()).take();
        match refusal {
            Some(refusal) => Ok(refusal),
            None => outcome.map(Answer::Result),
        }
    }

    /// Run the named command as tools/call would, if its effect matches the
    /// relay. A key given to `command_change` itself is kept by the call that
    /// runs it ([`super::once`]); one among the arguments, by this.
    async fn run(&self, relay: &'static str, args: Relay) -> Result<Map<String, Value>, Error> {
        let name = args.command.as_str();
        let name = now_called(self.renamed, name).unwrap_or(name);
        let command = (self.every.iter())
            .find(|c| c.name == name)
            .ok_or_else(|| refusal(&self.closed, name).unwrap_or_else(|| unknown(name)))?;
        let with = self.runs.with(command);
        admits(relay, name, command.effect, with)?;
        let mut inner = Value::Object(args.arguments.unwrap_or_default());
        super::target(&self.node, &mut inner)?;
        let run = |args| (command.call)(args);
        let outcome = self.once.run(command, inner, run).await;
        super::call_log::relayed(
            relay,
            name,
            self.node.as_str(),
            if outcome.is_ok() { "ok" } else { "failed" },
        );
        outcome.map(|value| match value {
            Value::Object(fields) => fields,
            // MCP structured results are objects. Preserve the command's value inside one.
            other => Map::from_iter([("result".into(), other)]),
        })
    }

    /// `command_search`, over this node's commands and the forwarded servers'
    /// tools. When one of those does not answer, the rest is searched and the
    /// answer says so.
    async fn search(&self, args: SearchCommands) -> Result<CommandsFound, Error> {
        let asked = (self.forward.iter()).map(|it| it.upstream.tools_within(SEARCH_WAITS));
        let answers = join_all(asked).await;
        let (mut theirs, mut silent) = (Vec::new(), Vec::new());
        for (server, answer) in self.forward.iter().zip(answers) {
            match answer {
                Ok(listed) => theirs.push((server.area, listed.tools)),
                Err(error) => {
                    eprintln!("ahjo: {error}; its tools are not searched");
                    silent.push(server.area);
                }
            }
        }
        let own = Entry::commands(&self.every, self.runs);
        let forwarded = (theirs.iter())
            .flat_map(|(area, tools)| tools.iter().map(move |tool| (*area, tool)))
            .filter(|(_, tool)| !self.every.iter().any(|c| tool["name"] == c.name))
            .filter_map(|(area, tool)| Entry::forwarded(tool, area, self.runs));
        let every: Vec<Entry> = own.chain(forwarded).collect();
        let missing = (!silent.is_empty()).then(|| {
            format!(
                "The {} tools could not be searched now.",
                silent.join(" and ")
            )
        });
        let room = missing.as_ref().map_or(0, |said| said.len() + 20);
        let mut found = find(&every, self.vocabulary, args, room)?;
        if let Some(missing) = missing {
            found.hint = Some(match found.hint {
                Some(hint) => format!("{hint} {missing}"),
                None => missing,
            });
        }
        Ok(found)
    }
}

fn unknown(name: &str) -> Error {
    Error::new(
        "unknown_command",
        format!("no command {name} on this node; command_search finds them"),
    )
}

/// Whether `relay` runs `name`, which does `effect` and is run here with the
/// tool `with`; else why not, and what to do.
fn admits(relay: &str, name: &str, effect: Effect, with: Option<&str>) -> Result<(), Error> {
    let elsewhere = "hand the work to an agent with session_launch, or leave it to the user";
    match (relay == READ, effect.reads()) {
        (true, false) => {
            let what = if effect == Effect::Destroys {
                "deletes or overwrites"
            } else {
                "changes"
            };
            Err(Error::new(
                "not_read_only",
                match with {
                    Some(tool) => format!("{name} {what} something: run it with {tool}"),
                    None => format!(
                        "{name} {what} something, which this connector does not do: {elsewhere}"
                    ),
                },
            ))
        }
        (false, true) => Err(Error::new(
            "read_only",
            format!("{name} only reads: run it with command_read, which needs no confirmation"),
        )),
        _ => Ok(()),
    }
}

/// How long a search waits for the forwarded servers' lists.
const SEARCH_WAITS: Duration = Duration::from_secs(2);

/// The most bytes an answer of `command_search` takes, a schema aside.
const MOST_BYTES: usize = 1_000;

/// The most bytes an answer takes with the schema of a clear match. A longer
/// schema is given by the command's exact name, whole however long it is: who
/// asks for it so means to run it.
const MOST_WITH_SCHEMA: usize = 2_000;

/// The longest name a forwarded tool is found by, in bytes, as MCP has it.
const LONGEST_NAME: usize = 128;

/// The most bytes of a match's description, arguments and reason, so that one
/// match always fits.
const MOST_OF_ONE: [usize; 3] = [200, 200, 100];

/// The most bytes of a query that an answer says again.
const MOST_SAID: usize = 60;

/// How many matches one `command_search` answer gives at most.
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

/// What `command_search` finds: a command of this node, or a tool of a
/// server the set forwards.
struct Entry<'a> {
    name: &'a str,
    /// Its area's name, which is the noun of a command's.
    area: &'a str,
    /// The words of its name, the area first.
    words: Vec<&'a str>,
    effect: Effect,
    run_with: Option<&'a str>,
    description: &'a str,
    schema: Schema<'a>,
}

enum Schema<'a> {
    Command(&'a Command),
    Tool(&'a Value),
}

impl<'a> Entry<'a> {
    /// Those of `every` that a search finds ([`Command::unsearched`]).
    fn commands(every: &'a [Command], runs: Runs) -> impl Iterator<Item = Entry<'a>> {
        (every.iter())
            .filter(|command| !command.unsearched)
            .map(move |command| Entry::command(command, runs))
    }

    fn command(command: &'a Command, runs: Runs) -> Entry<'a> {
        Entry {
            name: command.name,
            area: noun(command.name),
            words: command.name.split('_').collect(),
            effect: command.effect,
            run_with: runs.with(command),
            description: &command.description,
            schema: Schema::Command(command),
        }
    }

    /// `tool`, as the server of `area` lists it; none when it has no name
    /// that can be given back ([`LONGEST_NAME`]).
    fn forwarded(tool: &'a Value, area: &'a str, runs: Runs) -> Option<Entry<'a>> {
        let name = tool["name"].as_str()?;
        if name.is_empty() || escaped(name) > LONGEST_NAME {
            return None;
        }
        let effect = effect(tool);
        // `search` of the brain is found as `brain_search` would be.
        let own = name.split('_').filter(|word| *word != area);
        Some(Entry {
            name,
            area,
            words: std::iter::once(area).chain(own).collect(),
            effect,
            run_with: Some(runs.with_forwarded(name, effect)),
            description: tool["description"].as_str().unwrap_or_default(),
            schema: Schema::Tool(tool),
        })
    }

    /// Its input schema, with the key where the tool that runs it takes one.
    fn schema(&self) -> Value {
        match self.schema {
            Schema::Command(command) => {
                let mut schema = (command.schema)();
                super::light::lighten(&mut schema);
                super::once::offer(command, &mut schema);
                schema
            }
            Schema::Tool(tool) => {
                let mut schema = match &tool["inputSchema"] {
                    Value::Null => serde_json::json!({ "type": "object" }),
                    schema => schema.clone(),
                };
                if !self.effect.reads() && self.run_with == Some(CHANGE) {
                    super::once::offer_key(&mut schema);
                }
                schema
            }
        }
    }

    /// It as a match, with its schema if `whole`.
    fn matched(&self, why: &str, whole: bool) -> CommandMatch {
        let [most, most_arguments, most_why] = MOST_OF_ONE;
        let mut schema = self.schema();
        let arguments = arguments(&schema);
        let description = short(self.description, most);
        if whole && description != self.description && schema.is_object() {
            schema["description"] = self.description.into();
        }
        CommandMatch {
            name: self.name.to_owned(),
            does: self.effect.word(),
            run_with: self.run_with.map(str::to_owned),
            description,
            arguments: (!whole).then(|| short(&arguments, most_arguments)),
            why: short(why, most_why),
            input_schema: whole.then_some(schema),
        }
    }
}

/// How many bytes `text` takes inside a JSON string.
fn escaped(text: &str) -> usize {
    text.chars().map(escaped_char).sum()
}

fn escaped_char(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if c < ' ' => 6,
        c => c.len_utf8(),
    }
}

/// `text` in at most `most` bytes of JSON: whole, to the end of a sentence,
/// or cut at a word with an ellipsis.
fn short(text: &str, most: usize) -> String {
    if escaped(text) <= most {
        return text.to_owned();
    }
    let mut left = most - " …".len();
    let end = text.char_indices().find_map(|(at, c)| {
        let takes = escaped_char(c);
        (takes > left).then_some(at).or_else(|| {
            left -= takes;
            None
        })
    });
    let kept = &text[..end.unwrap_or(text.len())];
    // A sentence that takes up half the room says enough.
    if let Some(at) = kept.rfind(". ").filter(|at| *at >= most / 2) {
        return format!("{} …", &kept[..=at]);
    }
    let word = kept.rfind(' ').filter(|at| *at > 0).unwrap_or(kept.len());
    format!("{}…", kept[..word].trim_end_matches([',', ';', ':']))
}

/// `command_search`: a command by its exact name, with its schema; else the
/// commands whose area, name or description holds the query's words or what
/// the vocabulary says they mean, best first, as many as [`MOST_BYTES`]
/// hold at a time, the best with its schema when it is the clear one; else
/// the names nearest to the query and the areas, so a caller always has a
/// next step. A name among other words comes first with its schema, and what
/// the words find after it. `room` is left free for what the caller adds.
fn find(
    every: &[Entry],
    vocabulary: Vocabulary,
    args: SearchCommands,
    room: usize,
) -> Result<CommandsFound, Error> {
    let (most, most_with_schema) = (MOST_BYTES - room, MOST_WITH_SCHEMA - room);
    let offset = match args.cursor.as_deref() {
        None => 0,
        Some(cursor) => cursor.parse::<usize>().map_err(|_| {
            Error::new(
                "invalid_argument",
                format!("cursor {cursor} is not one command_search gave; ask again without it"),
            )
        })?,
    };
    let area = args.area.as_deref().map(|a| a.trim().to_lowercase());
    let candidates: Vec<&Entry> = every
        .iter()
        .filter(|c| {
            args.effect
                .is_none_or(|e| (e == SearchEffect::Read) == c.effect.reads())
                && area.as_deref().is_none_or(|area| c.area == area)
        })
        .collect();
    let asked = args.query.as_deref().unwrap_or_default().trim();
    let query = asked.to_lowercase();
    // A command's exact name, as `issue_edit`, `issue edit` or `issue-edit`.
    let named = |said: &str| {
        let form = one_form(said);
        let same = |c: &&&Entry| one_form(c.name) == form;
        (candidates.iter().find(|c| c.name == said)).or_else(|| candidates.iter().find(same))
    };
    if let Some(command) = named(asked) {
        return Ok(CommandsFound {
            commands: vec![command.matched("its name", true)],
            total: 1,
            ..CommandsFound::default()
        });
    }
    // Or the one name among its words, as in `schema of issue_edit`.
    let mut among = asked
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.chars().all(char::is_alphanumeric))
        .filter_map(named);
    let named = among.next().filter(|_| among.next().is_none()).copied();
    let terms = terms(&query, vocabulary);
    // How many matches are near the best; the first page shows only those.
    let mut strong = usize::MAX;
    // Whether the best is the one meant: each word met it, and no other is
    // near.
    let mut clear = false;
    // Said when the best match leaves much of what was asked unmet.
    let mut partly = None;
    let mut ranked: Vec<(&Entry, String)> = if terms.is_empty() {
        if area.is_none() && args.effect.is_none() {
            return Ok(CommandsFound {
                areas: areas(every),
                hint: Some(
                    "Ask again with what you want done in plain words, or with one of these as \
                     area, to see what each command does and how to run it."
                        .into(),
                ),
                ..CommandsFound::default()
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
        let mut scored: Vec<(f64, usize, &Entry, Vec<String>, usize)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(at, command)| {
                let (score, why, met) = score(command, &terms, &weights);
                (score > 0.0).then_some((score, at, *command, why, met))
            })
            .collect();
        // Of two that match equally well, the one whose name says less that
        // was not asked for. Scores are compared rounded: what rounding error
        // leaves between equal sums is no order.
        let near = |score: f64| (score * 1e6).round();
        scored.sort_by(|a, b| {
            near(b.0)
                .total_cmp(&near(a.0))
                .then_with(|| a.2.words.len().cmp(&b.2.words.len()))
                .then(a.1.cmp(&b.1))
        });
        if offset == 0
            && named.is_none()
            && let Some((_, _, best, _, _)) = scored.first()
        {
            partly = unmet(best, &terms, &weights);
        }
        // A match much weaker than the best is noise on the first page. So
        // is one by a single word of its name once two of the best's were
        // meant, a noun and a verb: the noun alone is not enough, nor the
        // verb, however rare the words are among all the commands. They are
        // still matches, on the pages after.
        if let Some((most, _, _, why, met)) = scored.first() {
            let (most, meets_all, met) = (*most, why.len() == terms.len(), *met);
            let is_weak = |met_too: usize| met >= 2 && met_too < 2;
            scored.sort_by_key(|s| is_weak(s.4));
            strong = (scored.iter())
                .filter(|s| s.0 * 3.0 >= most * 2.0 && !is_weak(s.4))
                .count();
            clear = strong == 1 && meets_all;
        }
        scored
            .into_iter()
            .map(|(_, _, c, why, _)| (c, why.join(", ")))
            .collect()
    };
    if let Some(named) = named {
        let at = ranked.iter().position(|(c, _)| c.name == named.name);
        if let Some(at) = at {
            ranked.remove(at);
        }
        ranked.insert(0, (named, "its name".to_owned()));
        if at.is_none_or(|at| at >= strong) {
            strong = strong.saturating_add(1);
        }
    }
    if ranked.is_empty() {
        let within = match &area {
            Some(area) if candidates.is_empty() => {
                format!(" There is no area {}.", short(area, MOST_SAID))
            }
            _ => String::new(),
        };
        let mut found = CommandsFound {
            near: nearest(every, &query),
            areas: areas(every),
            hint: Some(format!(
                "No command matched \"{}\".{within} Ask again with another word for it, one of \
                 these areas, or a command's exact name.",
                short(&query, MOST_SAID)
            )),
            ..CommandsFound::default()
        };
        while bytes(&found) > most && found.near.pop().is_some() {}
        return Ok(found);
    }
    let total = ranked.len();
    if offset > total {
        return Err(Error::new(
            "invalid_argument",
            format!("cursor {offset} is past the {total} matches; ask again without it"),
        ));
    }
    let page = if offset == 0 { PAGE.min(strong) } else { PAGE };
    let first = ranked
        .get(offset)
        .map(|(command, why)| (*command, why.clone()));
    let whole = first
        .filter(|_| offset == 0 && (clear || named.is_some()))
        .map(|(command, why)| command.matched(&why, true));
    let commands: Vec<CommandMatch> = ranked
        .into_iter()
        .skip(offset)
        .take(page)
        .map(|(command, why)| command.matched(&why, false))
        .collect();
    let answer = |count: usize| {
        let next = offset + count;
        CommandsFound {
            commands: commands[..count].to_vec(),
            total,
            next_cursor: (next < total).then(|| next.to_string()),
            hint: partly.clone().or_else(|| {
                (offset == 0 && strong < PAGE.min(total) && count == strong)
                    .then(|| "Weaker matches follow under next_cursor.".to_owned())
            }),
            ..CommandsFound::default()
        }
    };
    // As many as fit, and one always.
    for count in (2..=commands.len()).rev() {
        let mut found = answer(count);
        let fits = bytes(&found) <= most;
        if let Some(whole) = &whole {
            found.commands[0] = whole.clone();
            if fits && bytes(&found) <= most_with_schema {
                return Ok(found);
            }
        } else if fits {
            return Ok(found);
        }
    }
    let mut found = answer(commands.len().min(1));
    if let Some(whole) = whole {
        let without = std::mem::replace(&mut found.commands[0], whole);
        if bytes(&found) > most_with_schema {
            // The cursor says as much.
            found.hint = None;
        }
        if named.is_none() && bytes(&found) > most_with_schema {
            let ask = format!(
                "Search for {} by its exact name for its input schema.",
                without.name
            );
            found.hint = Some(match found.hint {
                Some(hint) => format!("{hint} {ask}"),
                None => ask,
            });
            found.commands[0] = without;
        }
    }
    Ok(found)
}

/// `name` in the one form that names are compared in.
fn one_form(name: &str) -> String {
    name.to_lowercase().replace([' ', '-'], "_")
}

/// How many bytes `found` is as it is sent.
fn bytes(found: &CommandsFound) -> usize {
    serde_json::to_string(found).map_or(0, |text| text.len())
}

/// The areas of `every`, in the node's order.
fn areas(every: &[Entry]) -> Vec<String> {
    let mut areas: Vec<String> = Vec::new();
    for entry in every {
        if !areas.iter().any(|area| area == entry.area) {
            areas.push(entry.area.to_owned());
        }
    }
    areas
}

/// The names most like `query`, for one that matched nothing: a word of it
/// mistyped, or a name half remembered.
fn nearest(every: &[Entry], query: &str) -> Vec<String> {
    let said: Vec<&str> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() > 2 && !FILLER.contains(word))
        .take(12)
        .collect();
    let mut like: Vec<(f64, &str)> = every
        .iter()
        .map(|entry| {
            let best = |word: &&str| {
                (entry.words.iter())
                    .map(|own| alike(word, own))
                    .fold(0.0, f64::max)
            };
            (
                said.iter().map(best).filter(|s| *s >= 0.5).sum(),
                entry.name,
            )
        })
        .filter(|(score, _)| *score > 0.0)
        .collect();
    like.sort_by(|a, b| b.0.total_cmp(&a.0));
    like.into_iter()
        .take(5)
        .map(|(_, name)| name.to_owned())
        .collect()
}

/// How alike two words are, 0 to 1: the share of their letter pairs that
/// both have.
fn alike(a: &str, b: &str) -> f64 {
    let pairs =
        |word: &str| -> Vec<(char, char)> { word.chars().zip(word.chars().skip(1)).collect() };
    let (a, mut b) = (pairs(a), pairs(b));
    let all = a.len() + b.len();
    let mut both = 0;
    for pair in a {
        if let Some(at) = b.iter().position(|other| *other == pair) {
            b.swap_remove(at);
            both += 1;
        }
    }
    if all == 0 {
        0.0
    } else {
        2.0 * both as f64 / all as f64
    }
}

/// The noun a command's name starts with: `issue` of `issue_edit`.
fn noun(name: &str) -> &str {
    name.split('_').next().unwrap_or(name)
}

/// How well `command` answers `terms`, each weighed as given; which word
/// matched where; and how many words of its name they met.
fn score(command: &Entry, terms: &[Term], weights: &[f64]) -> (f64, Vec<String>, usize) {
    let mut total = 0.0;
    let mut why = Vec::new();
    let mut met = Vec::new();
    for (term, weight) in terms.iter().zip(weights) {
        let Some((points, part)) = hit(command, term) else {
            continue;
        };
        total += points as f64 * weight;
        if command.words.contains(&&*part) && !met.contains(&part) {
            met.push(part.clone());
        }
        why.push(if part == term.said {
            part
        } else {
            format!("{} → {part}", term.said)
        });
    }
    (total, why, met.len())
}

/// What to say when `best`, the best match, leaves at least half of what the
/// query says unmet, by weight: which words those are. Whether it is what was
/// asked for all the same is the reader's to judge: an unusual word is unmet
/// as often as a missing command's. A word found only in its description is
/// half met.
fn unmet(best: &Entry, terms: &[Term], weights: &[f64]) -> Option<String> {
    let (mut all, mut left, mut words) = (0.0, 0.0, Vec::new());
    for (term, weight) in terms.iter().zip(weights) {
        all += weight;
        match hit(best, term) {
            None => {
                left += weight;
                words.push(term.said.as_str());
            }
            Some((1, _)) => left += weight / 2.0,
            Some(_) => {}
        }
    }
    (left * 2.0 >= all && !words.is_empty()).then(|| {
        format!(
            "The best match says nothing of \"{}\". If none of these does what you want, there may \
             be no command for it.",
            short(&words.join(" "), MOST_SAID)
        )
    })
}

/// Where `term` meets `command`, best first: a noun (the name's first
/// word, or the thing a longer name ends with, as `quota` of
/// `harness_show_quota`) counts 4, the verb 3, another word of the name 2,
/// a word of its description 1. A thing the query says in another form counts
/// as a verb: `comment` is what issue_comment does as much as it is among the
/// comments of issue_list_comments. The form of a word that the vocabulary
/// gives says nothing, as the query did not choose it.
fn hit(command: &Entry, term: &Term) -> Option<(usize, String)> {
    let matches = |word: &str| {
        term.means.iter().any(|m| same(m, word))
            || term.word.as_deref().is_some_and(|said| same(said, word))
    };
    let words = &command.words;
    // A meaning that is a whole command's name holds for that command alone.
    if term.means.contains(&command.name) {
        return Some((3, words.get(1).unwrap_or(&words[0]).to_string()));
    }
    let object = (words.len() > 2).then(|| words[words.len() - 1]);
    if let Some(noun) = std::iter::once(words[0]).chain(object).find(|w| matches(w)) {
        let meant = term.means.iter().any(|means| same(means, noun));
        let points = if noun == words[0] || meant || term.said == *noun {
            4
        } else {
            3
        };
        return Some((points, noun.to_owned()));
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
        direct: &[],
    };

    const WORDS: Vocabulary = &[
        ("ticket", "issue"),
        ("close", "edit"),
        ("hand off", "launch"),
        ("finish", "issue_edit"),
        ("finish", "run_approve"),
    ];

    fn search(every: &[Command], args: Value) -> Value {
        let every: Vec<Entry> = Entry::commands(every, ALL).collect();
        json!(find(&every, WORDS, serde_json::from_value(args).unwrap(), 0).unwrap())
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

    /// A word can mean another command for each noun: a meaning that is a whole
    /// command's name holds for that one alone.
    #[test]
    fn a_word_that_means_one_command_finds_it_by_its_noun() {
        for (query, name) in [
            ("finish a ticket", "issue_edit"),
            ("finish a run", "run_approve"),
        ] {
            let found = search(&every(), json!({ "query": query }));
            assert_eq!(names(&found), [name], "{found}");
        }
    }

    /// A command that shares one word with the query is not passed off as the
    /// one asked for (ahjo-38ri0).
    #[test]
    fn what_the_best_match_leaves_unmet_is_said() {
        let hint = |query: &str| {
            let found = search(&every(), json!({ "query": query }));
            assert!(!names(&found).is_empty(), "{found}");
            found["hint"].as_str().unwrap_or_default().to_owned()
        };
        let said = hint("rebase the git branch of a run");
        assert!(said.contains("\"rebase git branch\""), "{said}");
        assert!(said.contains("there may be no command for it"), "{said}");
        for met in ["approve a run", "close the ticket about ropes"] {
            assert!(!hint(met).contains("may be no command"), "{met}");
        }
    }

    /// Once a command answers both the noun and the verb, one that has the
    /// verb alone is not beside it, though the verb is a rare word.
    #[test]
    fn a_verb_alone_is_weak_beside_a_noun_and_a_verb() {
        let mut every = every();
        every.push(command("ask_approve", Effect::Writes, "Approve an ask."));
        // Runs are common, so that approving weighs far more.
        every.extend([(); 60].map(|()| command("run_stop", Effect::Writes, "Stop a run.")));
        let both = search(&every, json!({ "query": "approve run" }));
        assert_eq!(names(&both)[0], "run_approve", "{both}");
        assert!(!names(&both).contains(&"ask_approve"), "{both}");
        let alone = search(&every, json!({ "query": "approve" }));
        assert!(names(&alone).contains(&"ask_approve"), "{alone}");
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
        assert_eq!(found["commands"][0]["run_with"], "command_change");
        assert_eq!(found["commands"][0]["why"], "approve, run");
        // Both words met it and no other command is near: it is the one
        // meant, and its schema comes with it.
        assert_eq!(found["commands"][0]["input_schema"]["type"], "object");
        // A change that would happen again on a repeat says it takes a key.
        let fields = &found["commands"][0]["input_schema"]["properties"];
        assert_eq!(fields["idempotency_key"]["type"], "string", "{found}");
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

        // Two match alike, or a word met nothing: which is meant is not
        // clear, and no schema comes.
        for query in ["issue", "approve the coffee run"] {
            let found = search(&every, json!({ "query": query }));
            assert!(
                found["commands"][0].get("input_schema").is_none(),
                "{found}"
            );
        }
    }

    /// The matches of one answer stay under [`MOST_BYTES`] however long the
    /// commands say what they do; the pages hold each once, and the schema of
    /// one asked for by name holds the whole of what was cut.
    #[test]
    fn an_answer_stays_short_and_the_rest_follows() {
        let long: &'static str = Box::leak("Lights ä lamp, slowly. ".repeat(40).into_boxed_str());
        let every: Vec<Command> = (0..12)
            .map(|i| {
                let name: &'static str = Box::leak(format!("lamp_light{i}").into_boxed_str());
                command(name, Effect::Reads, long)
            })
            .collect();
        let (mut seen, mut cursor) = (Vec::new(), json!(null));
        while seen.is_empty() || cursor.is_string() {
            let found = search(&every, json!({ "query": "lamp", "cursor": cursor }));
            assert!(found.to_string().len() <= MOST_BYTES, "{found}");
            seen.extend(names(&found).into_iter().map(str::to_owned));
            cursor = found["next_cursor"].clone();
        }
        assert_eq!(seen.len(), 12, "{seen:?}");
        let one = search(&every, json!({ "query": "lamp_light3" }));
        let one = &one["commands"][0];
        assert!(one["description"].as_str().unwrap().ends_with('…'), "{one}");
        assert_eq!(one["input_schema"]["description"], long);
    }

    /// A forwarded server's list is not Ahjo's: odd names, words and schemas
    /// neither break a search nor make its answer long.
    #[test]
    fn odd_forwarded_tools_are_searched_safely() {
        let odd = "\u{1}\"ä".repeat(400);
        let name = "n".repeat(LONGEST_NAME);
        let writes = json!({ "readOnlyHint": false, "destructiveHint": false });
        let mut tools = vec![
            json!({ "name": "", "description": "lamp" }),
            json!({ "name": "n".repeat(LONGEST_NAME + 1), "description": "lamp" }),
            json!({ "description": "lamp" }),
        ];
        for (at, properties) in [json!(null), json!("x"), json!([1]), json!({ &odd: {} })]
            .into_iter()
            .enumerate()
        {
            tools.push(json!({
                "name": format!("{at}{}", &name[1..]),
                "description": format!("lamp {odd}"),
                "inputSchema": { "type": "object", "properties": properties },
                "annotations": writes,
            }));
        }
        let theirs = |tool| Entry::forwarded(tool, "lamps", ALL);
        let every: Vec<Entry> = tools.iter().filter_map(theirs).collect();
        assert_eq!(every.len(), 4);
        let exact = every[3].name;
        for query in ["lamp", exact, &name, &odd] {
            let args = serde_json::from_value(json!({ "query": query })).unwrap();
            let mut found = json!(find(&every, &[], args, 0).unwrap());
            for one in found["commands"].as_array_mut().unwrap() {
                one.as_object_mut().unwrap().remove("input_schema");
            }
            let bytes = found.to_string().len();
            assert!(bytes <= MOST_BYTES, "{bytes}: {found}");
        }
    }

    #[test]
    fn a_text_is_cut_at_a_sentence_or_a_word() {
        assert_eq!(short("Read it.", 20), "Read it.");
        assert_eq!(
            short("Read it whole. Then more of it.", 20),
            "Read it whole. …"
        );
        assert_eq!(short("one, two, three, four", 14), "one, two…");
        assert_eq!(short("ääääääääää", 10), "äää…");
    }

    #[test]
    fn an_exact_name_is_looked_up_with_its_schema() {
        for query in ["issue_edit", "issue edit", "Issue-Edit"] {
            let found = search(&every(), json!({ "query": query }));
            assert_eq!(names(&found), ["issue_edit"], "{query}");
            assert_eq!(found["commands"][0]["input_schema"]["type"], "object");
        }
    }

    /// A name among other words comes first with its schema; what the words
    /// find besides is not hidden, and is counted.
    #[test]
    fn a_name_among_words_comes_before_what_they_find() {
        for query in ["schema of issue_edit", "`issue-edit`, not issues"] {
            let found = search(&every(), json!({ "query": query }));
            assert_eq!(names(&found)[0], "issue_edit", "{found}");
            let one = &found["commands"][0];
            assert_eq!(one["why"], "its name");
            assert_eq!(one["input_schema"]["type"], "object");
            assert_eq!(found["total"], 2, "{found}");
            let cursor = json!({ "query": query, "cursor": found["next_cursor"] });
            let rest = match found["next_cursor"].is_string() {
                true => names(&search(&every(), cursor)) == ["issue_list"],
                false => names(&found)[1..] == ["issue_list"],
            };
            assert!(rest, "{found}");
        }
    }

    /// A forwarded server names its tools as it likes: each is found by its
    /// name as it was given.
    #[test]
    fn a_name_is_found_in_whatever_form_it_has() {
        for name in ["make-image", "Make_Image", "makeImage"] {
            let tools = [name, "image_show"]
                .map(|name| json!({ "name": name, "description": "Of an image." }));
            let every: Vec<Entry> = (tools.iter())
                .filter_map(|tool| Entry::forwarded(tool, "lamp", ALL))
                .collect();
            let args = serde_json::from_value(json!({ "query": name })).unwrap();
            let found = json!(find(&every, &[], args, 0).unwrap());
            assert_eq!(names(&found), [name], "{found}");
            assert!(found["commands"][0]["input_schema"].is_object(), "{found}");
        }
    }

    /// What the caller adds to an answer has room within its most.
    #[test]
    fn room_is_left_for_what_is_added() {
        let size = |length: usize, room: usize| {
            let tool = json!({
                "name": "lamp_light", "description": "Light a lamp.",
                "inputSchema": { "type": "object", "properties": {
                    "how": { "type": "string", "description": "x".repeat(length) } } },
            });
            let every = [Entry::forwarded(&tool, "lamp", ALL).unwrap()];
            let args = serde_json::from_value(json!({ "query": "light the lamp" })).unwrap();
            bytes(&find(&every, &[], args, room).unwrap())
        };
        // The longest schema that is given when nothing is added.
        let length = (1..MOST_WITH_SCHEMA)
            .rfind(|length| size(*length, 0) > MOST_BYTES)
            .unwrap();
        assert!(size(length, 0) <= MOST_WITH_SCHEMA);
        assert!(size(length, 80) + 80 <= MOST_WITH_SCHEMA);
    }

    /// A clear match in words comes without a schema that would make the
    /// answer long, and says how to have it.
    #[test]
    fn a_long_schema_is_given_by_name_only() {
        let tool = json!({
            "name": "lamp_light", "description": "Light a lamp.",
            "inputSchema": { "type": "object", "properties": {
                "how": { "type": "string", "description": "x".repeat(MOST_WITH_SCHEMA) } } },
        });
        let every = [Entry::forwarded(&tool, "lamp", ALL).unwrap()];
        let search = |query: &str| {
            let args = serde_json::from_value(json!({ "query": query })).unwrap();
            json!(find(&every, &[], args, 0).unwrap())
        };
        let clear = search("light the lamp");
        let one = &clear["commands"][0];
        assert_eq!(one["arguments"], "how?, idempotency_key?");
        assert!(one.get("input_schema").is_none(), "{clear}");
        assert!(clear.to_string().len() <= MOST_BYTES, "{clear}");
        let hint = clear["hint"].as_str().unwrap();
        assert!(hint.contains("lamp_light by its exact name"), "{hint}");
        let named = search("lamp_light");
        let one = &named["commands"][0];
        assert_eq!(one["input_schema"]["type"], "object");
        assert!(one.get("arguments").is_none(), "{named}");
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
    fn nothing_found_gives_near_names_and_the_areas_with_a_next_step() {
        let every = every();
        let coffee = "make coffee ".repeat(200);
        for query in [json!({}), json!({ "query": coffee })] {
            let found = search(&every, query);
            assert_eq!(found["commands"], json!([]));
            assert_eq!(
                found["areas"],
                json!(["run", "relay", "issue", "session"]),
                "the areas alone, never every command"
            );
            assert!(found["hint"].as_str().unwrap().contains("Ask again"));
            assert!(found.to_string().len() <= MOST_BYTES, "{found}");
        }
        let typo = search(&every, json!({ "query": "aprove" }));
        assert_eq!(typo["commands"], json!([]));
        assert_eq!(typo["near"][0], "run_approve", "{typo}");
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
        let every: Vec<Entry> = Entry::commands(&every, ALL).collect();
        let wrong = find(
            &every,
            WORDS,
            serde_json::from_value(json!({ "query": "lamps", "cursor": "x" })).unwrap(),
            0,
        );
        assert_eq!(wrong.err().unwrap().code, "invalid_argument");
    }

    /// What a forwarded tool does is what its server says; one that says
    /// nothing is taken for the most it could do.
    #[test]
    fn a_forwarded_tool_does_what_its_hints_say() {
        for (hints, does) in [
            (json!({ "readOnlyHint": true }), Effect::Reads),
            (
                json!({ "readOnlyHint": false, "destructiveHint": false }),
                Effect::Writes,
            ),
            (
                json!({ "destructiveHint": false, "idempotentHint": true }),
                Effect::Sets,
            ),
            (json!({ "readOnlyHint": "true" }), Effect::Destroys),
            (json!(null), Effect::Destroys),
        ] {
            assert_eq!(effect(&json!({ "annotations": hints })), does, "{hints}");
        }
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
