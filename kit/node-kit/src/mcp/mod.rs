//! MCP: the areas' commands as tools for agents and AI apps. Each area is an
//! MCP server of its own, at `/mcp/<area>` (several as `/mcp/<a>,<b>`), and
//! the node's own commands are `/mcp/node`; `/mcp` serves every one, which
//! is what the command line reads. `ahjo mcp [--area <area>]...` offers the
//! same over stdio by relaying to the node. A product's server has one more,
//! [`AGENT`], which its own `mcp` command relays to. Every call is logged.
//! There are no permissions here: a caller reaches what the node's user does.

mod call_log;
mod calls;
mod http;
mod light;
mod new_clients;
mod notice;
mod once;
pub(crate) use once::{CONFLICT as IDEMPOTENCY_CONFLICT, Once};
mod rpc;
mod sets;
mod stdio;
mod summary;
mod test_proof;
mod upstream;

use ahjo_core::{Error, NodeId};
use axum::Router;
use axum::http::request::Parts;
use axum::response::Response;
use futures_util::future::join_all;
use serde_json::{Value, json};

use crate::closed::{Closed, refusal};
use crate::{AgentTools, Command, Effect};

pub use calls::Commands;
pub use http::PATH;
pub(crate) use http::{called, status};
/// What the connectors' door keeps in the node's dir that no chat may read or
/// change through a command: the record of their calls, the clients seen (a
/// chat that wrote a name there would keep it untold), those the user is not
/// told of yet, and the secret a test proves itself with.
pub const KEPT_FROM_CHATS: &[&str] = &[
    notice::CALLS,
    notice::CLIENTS,
    new_clients::UNTOLD,
    test_proof::PROOF,
];
pub(crate) use notice::{Door, call_id};
pub use sets::{
    Arrival, CHATS, Client, Forward, Reads, Renamed, SET_TOOLS, ToolSet, Vocabulary, chat_name,
    check, is_chat_name,
};
pub use stdio::stdio;
pub(crate) use stdio::{Relay, relay};
pub use summary::{cut, cut_markdown, fit, open_block, shortened, size, summary};
pub use upstream::Upstream;

/// Which door a command call came in by: MCP, which agents and the `ahjo`
/// command line use, or the app's `/api/call`. A command that holds agents
/// to more than the user (the files area's guards) asks [`transport`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Mcp,
    App,
}

tokio::task_local! {
    static TRANSPORT: Transport;
    static CONNECTOR: bool;
    static CONNECTOR_FILES: Option<std::sync::Arc<crate::config::ConnectorFiles>>;
    static CONNECTOR_SET: Option<String>;
    static CHAT: Option<String>;
    static NO_READ: bool;
}

/// Whether the call the current command runs for came through the
/// connectors' door (`[node] connectors`): a chat's, not this machine's.
/// A command that holds chats to less than the user (the files area's
/// paths withheld from connectors) asks this.
///
/// It is false outside a call, so it fails open: work a command hands to
/// another task or thread must carry it, as [`blocking`] and the kit's own
/// spawns do. A plain `tokio::spawn`, `spawn_blocking` or thread started
/// for a chat's call answers false there, and serves the chat what is
/// withheld from it.
pub fn through_connectors() -> bool {
    CONNECTOR.try_with(|c| *c).unwrap_or(false)
}

/// Whether the caller of the current command may also read: a product's chat
/// that the user let only write or ask may not, so an answer to it tells
/// nothing of what others wrote. True for any other caller. It fails open
/// outside a call, as [`through_connectors`] does.
pub fn may_read() -> bool {
    !NO_READ.try_with(|no| *no).unwrap_or(false)
}

/// `work` for a caller that may read, or not ([`may_read`]).
pub(crate) fn reading<F: std::future::Future>(
    may: bool,
    work: F,
) -> impl std::future::Future<Output = F::Output> {
    NO_READ.scope(!may, work)
}

/// The file policy for the current config-defined connector, if any.
pub fn connector_files() -> Option<std::sync::Arc<crate::config::ConnectorFiles>> {
    CONNECTOR_FILES.try_with(Clone::clone).ok().flatten()
}

/// The connector set for this call, or none outside its door.
/// Use this identity for connector-owned resources; never trust an argument.
pub fn connector_set() -> Option<String> {
    CONNECTOR_SET.try_with(Clone::clone).ok().flatten()
}

/// What the chat is called whose call the current command runs for
/// ([`Client::name`]): one at the connectors' door or, on a product's
/// server, one a node passes the call on for ([`FOR_CHAT`]). None for any
/// other caller. A command that records who made a change names the chat by
/// it, not the user.
pub fn chat() -> Option<String> {
    CHAT.try_with(Clone::clone).ok().flatten()
}

/// The transport of the call the current command runs for; none outside a
/// call, as when a test calls a command directly. It is the task's, so work
/// a command moves to a blocking thread goes through [`blocking`].
pub fn transport() -> Option<Transport> {
    TRANSPORT.try_with(|transport| *transport).ok()
}

/// `work` under the current call's transport, for work moved to a task of
/// its own (a keyed call in [`once`], a file transfer), where task-locals do not
/// follow: its connector, set and file roots go with it.
pub fn carry<F: std::future::Future>(work: F) -> impl std::future::Future<Output = F::Output> {
    let transport = transport();
    let connector = through_connectors();
    let work = reading(may_read(), work);
    let work = CONNECTOR_SET.scope(
        connector_set(),
        CONNECTOR.scope(
            connector,
            CONNECTOR_FILES.scope(
                connector_files(),
                CHAT.scope(chat(), crate::from::carry(work)),
            ),
        ),
    );
    async move {
        match transport {
            Some(transport) => TRANSPORT.scope(transport, work).await,
            None => work.await,
        }
    }
}

/// Runs `work` on a blocking thread as part of the current call, so
/// [`transport`] and [`through_connectors`] answer there as they do in the command.
pub async fn blocking<R: Send + 'static>(
    work: impl FnOnce() -> R + Send + 'static,
) -> Result<R, tokio::task::JoinError> {
    let transport = transport();
    let connector = through_connectors();
    let files = connector_files();
    let set = connector_set();
    let chat = chat();
    let sender = crate::from::sender();
    let work = move || crate::from::sync_scope(sender, work);
    let no_read = !may_read();
    tokio::task::spawn_blocking(move || {
        let work = || NO_READ.sync_scope(no_read, work);
        CONNECTOR_SET.sync_scope(set, || {
            CONNECTOR.sync_scope(connector, || {
                CONNECTOR_FILES.sync_scope(files, || {
                    CHAT.sync_scope(chat, || match transport {
                        Some(transport) => TRANSPORT.sync_scope(transport, work),
                        None => work(),
                    })
                })
            })
        })
    })
    .await
}

/// The MCP server of a product's tools for agents, which its areas give
/// ([`crate::Area::agent_tools`]); no area has the name.
pub const AGENT: &str = "agent";

/// Those of the tools of [`AGENT`] that change nothing, for an agent that
/// may only read; no area has the name.
pub const READ: &str = "read";

/// The group the node's own commands ([`crate::own`]) are served in. No
/// area takes this name: it is the config's `[node]` section.
pub const NODE: &str = crate::config::NODE;

/// One MCP server: an area's commands, or the node's own.
pub(crate) struct Group {
    pub name: &'static str,
    pub commands: Vec<Command>,
    /// The MCP server whose tools a set may forward in its place.
    pub upstream: Option<std::sync::Arc<Upstream>>,
    /// What a set that serves it says of it ([`crate::Area::hint`]).
    pub hint: Option<&'static str>,
}

/// A tool set as served: its tools, found among the groups, and its own.
#[derive(Clone)]
struct Set {
    name: String,
    files: Option<std::sync::Arc<crate::config::ConnectorFiles>>,
    instructions: String,
    tools: Vec<Command>,
    /// Tools it answers and does not list ([`ToolSet::unlisted`]).
    unlisted: Vec<Command>,
    /// The areas it leaves ([`ToolSet::leaves`]).
    leaves: Vec<&'static str>,
    /// The servers whose tools it lists after its own and calls through.
    forward: Vec<sets::Forwarded>,
    /// What its search and its two relays reach; none for a set without them.
    relays: Option<sets::Relays>,
    /// What marks a call through the connectors' door ([`ToolSet::mark`]).
    mark: Option<fn(&Arrival, &mut Value)>,
    /// What its tools were called before ([`ToolSet::renamed`]).
    renamed: Vec<Renamed>,
    /// The clients it knows ([`ToolSet::clients`]).
    clients: &'static [Client],
}

/// Whose tools these are, as its MCP clients and its log are told.
pub(crate) enum Server {
    /// Swarm's node. A call may name it with `node`.
    Node,
    /// A product's own server ([`crate::product`]), for one instance.
    Product {
        product: crate::product::Product,
        instance: String,
    },
}

impl Server {
    /// Its name to MCP clients, and what its log lines begin with.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Server::Node => "ahjo",
            Server::Product { product, .. } => product.name,
        }
    }

    fn introduction(&self, areas: &[&str]) -> String {
        let areas = areas.join(", ");
        match self {
            Server::Node => format!(
                "Ahjo, the user's node: {areas} tools. Each is one of its commands, also run as \
                 `ahjo <noun> <verb>`, and runs on this node."
            ),
            Server::Product { product, instance } => {
                format!("{}, the user's {instance}: {areas} tools.", product.title)
            }
        }
    }
}

/// The tools: every built area's commands, by area, and the tool sets.
pub(crate) struct Mcp {
    server: Server,
    node: NodeId,
    /// The idempotency keys calls named ([`once`]), unless its commands keep
    /// their own ([`Mcp::unkeyed`]).
    once: Option<std::sync::Arc<once::Once>>,
    groups: Vec<Group>,
    /// Commands that are no tool on any server here ([`Mcp::untooled`],
    /// [`Command::for_apps`]).
    untooled: Vec<Command>,
    sets: Vec<Set>,
    /// Areas the config turned off, named when a client asks for one.
    off: Vec<&'static str>,
    /// Areas that could not open their stored data, named with why.
    closed: std::sync::Arc<[Closed]>,
    /// What the connectors' door keeps and tells ([`notice`]).
    door: Option<notice::Door>,
}

/// What one endpoint serves: groups, as indexes into [`Mcp::groups`], or
/// one tool set.
pub(crate) enum Reach {
    Groups(Vec<usize>),
    Set(usize),
}

impl Mcp {
    pub(crate) fn new(
        server: Server,
        node: NodeId,
        mut groups: Vec<Group>,
        off: Vec<&'static str>,
        closed: &[Closed],
        sets: &[ToolSet],
        told: &crate::config::NodeSection,
    ) -> Mcp {
        let once = std::sync::Arc::new(once::Once::default());
        let mut untooled = Vec::new();
        for group in &mut groups {
            let (apart, tools) =
                (std::mem::take(&mut group.commands).into_iter()).partition(|it| it.for_apps);
            group.commands = tools;
            let apart: Vec<Command> = apart;
            untooled.extend(apart);
        }
        let sets = sets
            .iter()
            .map(|set| {
                // What its relays reach: every command but those of the
                // areas it leaves.
                let reached: std::sync::Arc<[Command]> = groups
                    .iter()
                    .filter(|g| !set.leaves(g.name))
                    .flat_map(|g| g.commands.iter().cloned())
                    .collect();
                // None where the user has no such server: nothing to say.
                let served = |&sets::Forward { area, lists }: &sets::Forward| {
                    let group = groups.iter().find(|g| g.name == area)?;
                    let upstream = group.upstream.clone()?;
                    Some(sets::Forwarded {
                        upstream,
                        area,
                        lists,
                    })
                };
                let forward: Vec<_> = set.forward.iter().filter_map(served).collect();
                let relays = sets::Relays {
                    every: reached.clone(),
                    closed: (closed.iter().filter(|area| !set.leaves(area.area)))
                        .cloned()
                        .collect(),
                    node: node.clone(),
                    vocabulary: set.vocabulary,
                    runs: sets::Runs::of(set),
                    renamed: set.renamed,
                    once: once.clone(),
                    forward: forward.clone(),
                };
                let mut instructions = (set.instructions)(told);
                for hint in (groups.iter().filter(|g| !set.leaves(g.name))).filter_map(|g| g.hint) {
                    instructions.push(' ');
                    instructions.push_str(hint);
                }
                // A command of an area turned off is not there to serve.
                let served = |names: &[&str]| {
                    let command = |name| reached.iter().find(|c| c.name == name).cloned();
                    (names.iter())
                        .filter_map(|&name| relays.tool(name).or_else(|| command(name)))
                        .collect()
                };
                Set {
                    name: set.name.into(),
                    files: None,
                    instructions,
                    tools: served(set.tools),
                    unlisted: served(set.unlisted),
                    leaves: groups
                        .iter()
                        .map(|g| g.name)
                        .filter(|&name| set.leaves(name))
                        .collect(),
                    forward,
                    relays: Some(relays),
                    mark: set.mark,
                    renamed: set.renamed.to_vec(),
                    clients: set.clients,
                }
            })
            .collect();
        Mcp {
            server,
            node,
            once: Some(once),
            groups,
            untooled,
            sets,
            off,
            closed: closed.into(),
            door: None,
        }
    }

    pub(crate) fn configured(
        mut self,
        config: &crate::config::Config,
        node: &crate::config::NodeSection,
        areas: &[&str],
    ) -> anyhow::Result<Self> {
        const FILE_TOOLS: &[&str] = &[
            "file_list",
            "file_read",
            "file_list_images",
            "file_read_image",
        ];
        const SHARED_TOOLS: &[&str] = &["media_make", "media_show"];
        for set in &config.connector_sets(node)? {
            let name = &set.name;
            anyhow::ensure!(
                !name.is_empty()
                    && name.len() <= 64
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                    && ![AGENT, READ, NODE].contains(&name.as_str())
                    && !areas.contains(&name.as_str())
                    && self.sets.iter().all(|other| other.name != *name),
                "invalid or duplicate connector set name {name:?}"
            );
            let instructions = std::fs::read_to_string(config.path(&set.instructions))?;
            let instructions = match &set.desk {
                Some(desk) => format!("{instructions}\nDecision desk: {desk}"),
                None => instructions,
            };
            let forward = match (&set.forward, &set.forward_token_file) {
                (Some(url), Some(token_file)) => vec![sets::Forwarded {
                    upstream: std::sync::Arc::new(
                        Upstream::new(url, format!("connector {name} bridge"))?
                            .with_token(&crate::config::private_text(&config.path(token_file))?)?,
                    ),
                    area: FORWARDED,
                    // The base names none of them.
                    lists: None,
                }],
                (None, None) => Vec::new(),
                _ => anyhow::bail!("connector {name} requires both forward and forward_token_file"),
            };
            let mut files = set.files.clone();
            for path in &mut files.roots {
                *path = config.path(path).canonicalize()?;
                anyhow::ensure!(path.is_dir(), "connector {name} root must be a folder");
            }
            for path in &mut files.withheld {
                *path = config.withheld_path(path)?;
            }
            if let Some(base) = &set.base {
                anyhow::ensure!(
                    set.tools.is_empty(),
                    "connector {name} names a base, so it takes the base's tools, not its own"
                );
                let base = self
                    .sets
                    .iter()
                    .find(|s| {
                        s.files.is_none() && ![AGENT, READ].contains(&&*s.name) && s.name == *base
                    })
                    .ok_or_else(|| {
                        anyhow::anyhow!("connector {name}'s base {base} is no compiled tool set")
                    })?;
                anyhow::ensure!(
                    !files.roots.is_empty()
                        || !base.tools.iter().any(|c| c.name.starts_with("file_")),
                    "connector {name} takes file tools from {}, so it needs file roots",
                    base.name
                );
                // Its search finds the tools of the server it forwards, never
                // of the base's.
                let relays = base.relays.clone().map(|relays| sets::Relays {
                    forward: forward.clone(),
                    ..relays
                });
                let tools = (base.tools.iter())
                    .map(|tool| {
                        (relays.as_ref())
                            .and_then(|relays| relays.tool(tool.name))
                            .unwrap_or_else(|| tool.clone())
                    })
                    .collect();
                let set = Set {
                    name: name.clone(),
                    instructions,
                    forward,
                    relays,
                    tools,
                    files: Some(std::sync::Arc::new(files)),
                    ..base.clone()
                };
                self.sets.push(set);
                continue;
            }
            let mut tools = Vec::<Command>::new();
            for tool in &set.tools {
                anyhow::ensure!(
                    (FILE_TOOLS.contains(&tool.as_str()) && !files.roots.is_empty())
                        || SHARED_TOOLS.contains(&tool.as_str()),
                    "tool {tool} is unavailable to configured connector {name}"
                );
                anyhow::ensure!(
                    !tools.iter().any(|c| c.name == tool),
                    "duplicate tool {tool}"
                );
                let command = self
                    .groups
                    .iter()
                    .flat_map(|group| &group.commands)
                    .find(|c| c.name == tool)
                    .ok_or_else(|| anyhow::anyhow!("tool {tool} is disabled or absent"))?;
                tools.push(command.clone());
            }
            self.sets.push(Set {
                name: name.clone(),
                instructions,
                tools,
                unlisted: Vec::new(),
                leaves: self.groups.iter().map(|g| g.name).collect(),
                forward,
                relays: None,
                files: Some(std::sync::Arc::new(files)),
                mark: None,
                renamed: Vec::new(),
                clients: &[],
            });
        }
        Ok(self)
    }

    /// Keeps the changes through the connectors' door and tells the user
    /// of what needs them ([`notice`]).
    pub(crate) fn door(mut self, door: Option<notice::Door>) -> Mcp {
        self.door = door;
        self
    }

    /// Takes `commands` for the command line and the app alone: no agent is
    /// offered them as tools, so none is talked into one by what it reads.
    pub(crate) fn untooled(mut self, commands: Vec<Command>) -> Mcp {
        self.untooled.extend(commands);
        self
    }

    /// Leaves the idempotency keys in the arguments, for commands that keep
    /// them themselves.
    pub(crate) fn unkeyed(mut self) -> Mcp {
        self.once = None;
        self
    }

    /// Serves `offered`, if there is any, as `name`: [`AGENT`] or [`READ`].
    pub(crate) fn offer(self, name: &str, offered: Vec<AgentTools>) -> Result<Mcp, Error> {
        match offered.iter().all(|area| area.tools.is_empty()) {
            true => Ok(self),
            false => self.with_set(name, offered),
        }
    }

    /// Serves `offered` as `name`, also when there is no tool in it.
    pub(crate) fn with_set(mut self, name: &str, offered: Vec<AgentTools>) -> Result<Mcp, Error> {
        let (instructions, tools, renamed) = together(offered)?;
        self.sets.push(Set {
            name: name.into(),
            files: None,
            instructions,
            tools,
            unlisted: Vec::new(),
            leaves: Vec::new(),
            forward: Vec::new(),
            relays: None,
            mark: None,
            renamed,
            clients: &[],
        });
        Ok(self)
    }

    pub(crate) fn routes(self: std::sync::Arc<Self>) -> Router {
        http::routes(self)
    }

    /// The connectors' door: the tool sets alone ([`crate::config::Connectors`]).
    pub(crate) fn connector_routes(self: std::sync::Arc<Self>) -> Router {
        http::connector_routes(self)
    }

    /// Whether the one tool set it serves has a tool called `name`.
    pub(crate) fn offers(&self, name: &str) -> bool {
        (self.sets.iter()).any(|set| set.tools.iter().any(|tool| tool.name == name))
    }

    /// Answers one message of a chat that has the one tool set it serves.
    pub(crate) async fn answers_chat(&self, parts: &Parts, body: &[u8]) -> Response {
        http::answer(self, &Reach::Set(0), (true, false), parts, body).await
    }

    /// The tool set `reach` is, if it is one.
    fn set_name(&self, reach: &Reach) -> Option<&str> {
        match reach {
            Reach::Set(at) => Some(self.sets[*at].name.as_str()),
            Reach::Groups(_) => None,
        }
    }

    /// Keeps a call `caller` made through the connectors' door ([`notice`])
    /// for [`Mcp::answered`] to record.
    fn notice(&self, caller: &rpc::Caller, tool: &str, args: Option<Value>, call: notice::Call) {
        let (Some(_), Some(args)) = (&self.door, args) else {
            return;
        };
        // The shared connector record keeps no payload of a set with files of
        // its own.
        if self
            .sets
            .iter()
            .any(|set| set.files.is_some() && Some(set.name.as_str()) == caller.set.as_deref())
        {
            return;
        }
        let tool = tool.to_owned();
        let kept = notice::Kept { tool, args, call };
        *caller.kept.lock().unwrap_or_else(|e| e.into_inner()) = Some(kept);
    }

    /// The message that answers `caller` is ready, `bytes` long: records the
    /// call it made through the connectors' door, if it made one.
    fn answered(&self, caller: &rpc::Caller, bytes: usize) {
        let kept = (caller.kept.lock().unwrap_or_else(|e| e.into_inner())).take();
        if let (Some(door), Some(kept)) = (&self.door, kept) {
            door.called(caller, &kept, bytes);
        }
    }

    /// Marks `args` of a call of `tool` through the connectors' door, as the
    /// set the call came by says ([`ToolSet::mark`]).
    fn mark(&self, caller: &rpc::Caller, tool: &str, id: &str, args: &mut Value) {
        if !caller.connector {
            return;
        }
        let Some(set) = self
            .sets
            .iter()
            .find(|set| Some(set.name.as_str()) == caller.set.as_deref())
        else {
            return;
        };
        if let Some(mark) = set.mark {
            let arrival = Arrival {
                tool,
                set: &set.name,
                product: notice::product(&caller.who),
                id,
                at: jiff::Zoned::now(),
            };
            mark(&arrival, args);
        }
    }

    /// Whether a message through the connectors' door is a test's, run on
    /// this machine. Takes its proof out of `headers`.
    fn take_test_proof(&self, headers: &mut axum::http::HeaderMap) -> bool {
        (self.door.as_ref()).is_some_and(|door| door.take_test_proof(headers))
    }

    /// A message came through the connectors' door to the set `reach`.
    fn arrived(&self, reach: &Reach, who: &str, headers: &axum::http::HeaderMap) {
        if let (Some(door), Some(set)) = (&self.door, self.set_name(reach)) {
            door.arrived(set, who, headers);
        }
    }

    /// Every group, as `/mcp` serves them.
    fn everything(&self) -> Reach {
        Reach::Groups((0..self.groups.len()).collect())
    }

    /// The groups `names` (`a,b`) asks for, or the one tool set it names,
    /// or why there is no such server.
    fn reach(&self, names: &str) -> Result<Reach, String> {
        self.reach_at(names, false)
    }

    fn reach_at(&self, names: &str, door: bool) -> Result<Reach, String> {
        let visible = |s: &Set| door || s.files.is_none();
        if let Some(at) = self.sets.iter().position(|s| visible(s) && s.name == names) {
            return Ok(Reach::Set(at));
        }
        let mut reach = Vec::new();
        for name in names.split(',') {
            match self.groups.iter().position(|g| g.name == name) {
                Some(at) if !reach.contains(&at) => reach.push(at),
                Some(_) => {}
                None if self.off.contains(&name) => {
                    return Err(format!("the area {name} is turned off on this node"));
                }
                None if let Some(area) = self.closed.iter().find(|area| area.area == name) => {
                    return Err(area.said.to_string());
                }
                None if self.sets.iter().any(|s| visible(s) && s.name == name) => {
                    return Err(format!("{PATH}/{name} is a tool set of its own"));
                }
                None => {
                    let mut servers = self.names(&self.everything());
                    servers.extend(
                        self.sets
                            .iter()
                            .filter(|s| visible(s))
                            .map(|s| s.name.as_str()),
                    );
                    return Err(format!(
                        "no MCP server {name}; this node's are {}",
                        servers.join(", ")
                    ));
                }
            }
        }
        // In the node's order, however they were named.
        reach.sort_unstable();
        Ok(Reach::Groups(reach))
    }

    fn names(&self, reach: &Reach) -> Vec<&str> {
        match reach {
            Reach::Groups(at) => at.iter().map(|&at| self.groups[at].name).collect(),
            Reach::Set(at) => vec![self.sets[*at].name.as_str()],
        }
    }

    fn commands<'a>(&'a self, reach: &'a Reach) -> Box<dyn Iterator<Item = &'a Command> + 'a> {
        match reach {
            Reach::Groups(at) => {
                Box::new(at.iter().flat_map(|&at| self.groups[at].commands.iter()))
            }
            Reach::Set(at) => Box::new(self.sets[*at].tools.iter()),
        }
    }

    /// The tools `reach` serves, as `tools/list` answers. Each runs on this
    /// node; `node` is taken (the command line names the node with it) but
    /// not listed, since no other node is reached yet.
    /// Output schemas come when the request's `_meta` asks for them
    /// ([`OUTPUTS`]).
    /// A set's schemas are light ([`light`]); the command line reads the
    /// areas' own, whole.
    /// A set that forwards other servers lists their tools after its own,
    /// those it names ([`sets::Forward::lists`]), as each server lists
    /// them; one whose name a tool of the set
    /// already has is left out, and logged. Their output schemas come when
    /// asked for too: a tool that lists one must answer `structuredContent`,
    /// which a client that reads text is not given ([`Reads`]).
    /// The old names that answer come in the result's `_meta` when the
    /// request's asks for them ([`RENAMED`]).
    async fn list(&self, reach: &Reach, meta: &Value) -> Value {
        let asked = meta[OUTPUTS] == true;
        let mut tools: Vec<Value> = self.commands(reach).map(|c| tool(c, asked)).collect();
        if let Reach::Set(_) = reach {
            for tool in &mut tools {
                light::lighten(&mut tool["inputSchema"]);
            }
        }
        // One of which it lists nothing need not be asked.
        let servers = self.forward(reach).iter();
        let servers: Vec<_> = (servers.filter(|it| it.lists != Some(&[]))).collect();
        let answers = join_all(servers.iter().map(|it| it.upstream.tools())).await;
        for (server, answer) in servers.into_iter().zip(answers) {
            match answer {
                Ok(theirs) => {
                    // A name the set gives may be the tool's old one.
                    let named: Option<Vec<String>> = server.lists.map(|named| {
                        let now = named.iter().filter_map(|name| theirs.tool(name));
                        now.map(|(name, _)| name.to_owned()).collect()
                    });
                    let listed = |tool: &Value| {
                        (named.as_ref())
                            .is_none_or(|named| named.iter().any(|name| tool["name"] == **name))
                    };
                    for mut theirs in theirs.tools.into_iter().filter(listed) {
                        if !asked && let Some(tool) = theirs.as_object_mut() {
                            tool.shift_remove("outputSchema");
                        }
                        let name = &theirs["name"];
                        if tools.iter().any(|t| t["name"] == *name) {
                            eprintln!(
                                "ahjo: a forwarded tool {name} has the name of one of Ahjo's; it is left out"
                            );
                        } else {
                            tools.push(theirs);
                        }
                    }
                }
                Err(error) => eprintln!("ahjo: {error}; its tools are not listed"),
            }
        }
        let mut listed = json!({ "tools": tools });
        if meta[RENAMED] == true
            && let Reach::Set(at) = reach
        {
            let offers = |name| self.commands(reach).any(|command| command.name == name);
            let was = self.sets[*at].renamed.iter().filter(|r| offers(r.now));
            listed["_meta"][RENAMED] = was.map(|r| (r.was, r.now)).collect();
        }
        listed
    }

    /// The one copy of an answer to give `caller`, if its client is known to
    /// read only that ([`Client::reads`]).
    fn reads(&self, reach: &Reach, caller: &rpc::Caller) -> Option<Reads> {
        let Reach::Set(at) = reach else { return None };
        if !caller.connector {
            return None;
        }
        sets::client(self.sets[*at].clients, notice::product(&caller.who))?.reads
    }

    /// What the chat is called that `caller` is, through the connectors'
    /// door.
    fn chat(&self, caller: &rpc::Caller) -> Option<String> {
        if !caller.connector {
            return None;
        }
        let set =
            (self.sets.iter()).find(|set| Some(set.name.as_str()) == caller.set.as_deref())?;
        let product = notice::product(&caller.who);
        Some(sets::chat_name(set.clients, product, &set.name))
    }

    /// The servers whose tools the set `reach` forwards.
    fn forward(&self, reach: &Reach) -> &[sets::Forwarded] {
        match reach {
            Reach::Set(at) => &self.sets[*at].forward,
            Reach::Groups(_) => &[],
        }
    }

    /// What the search and the two relays of the set `reach` reach.
    fn relays(&self, reach: &Reach) -> Option<&sets::Relays> {
        match reach {
            Reach::Set(at) => self.sets[*at].relays.as_ref(),
            Reach::Groups(_) => None,
        }
    }

    /// The command `name` runs on `reach`: a set answers a tool's old name
    /// too ([`ToolSet::renamed`]), and one it does not list
    /// ([`ToolSet::unlisted`]).
    fn command<'a>(&'a self, reach: &'a Reach, name: &str) -> Option<&'a Command> {
        let unlisted = match reach {
            Reach::Set(at) => self.sets[*at].unlisted.as_slice(),
            Reach::Groups(_) => &[],
        };
        let named = |name: &str| {
            (self.commands(reach).chain(unlisted)).find(|command| command.name == name)
        };
        named(name).or_else(|| match reach {
            Reach::Set(at) => named(sets::now_called(&self.sets[*at].renamed, name)?),
            Reach::Groups(_) => None,
        })
    }

    /// Why `name`, which [`Mcp::command`] does not find on `reach`, is
    /// refused when its area is closed. A set says it of what it reaches.
    fn closed(&self, reach: &Reach, name: &str) -> Option<ahjo_core::Error> {
        let Reach::Set(at) = reach else {
            return refusal(&self.closed, name);
        };
        let set = &self.sets[*at];
        let name = sets::now_called(&set.renamed, name).unwrap_or(name);
        refusal(&set.relays.as_ref()?.closed, name)
    }

    /// The command whose answer a call of `tool` with `args` gives: the
    /// tool's own, or the one `command_read` or `command_change` relays to.
    fn answering<'a>(
        &'a self,
        reach: &Reach,
        tool: &'a Command,
        args: &Value,
    ) -> Option<&'a Command> {
        if tool.name != sets::READ && tool.name != sets::CHANGE {
            return Some(tool);
        }
        let name = args.get("command")?.as_str()?;
        let renamed = self.relays(reach).map_or(&[][..], |relays| relays.renamed);
        let name = (renamed.iter().find(|r| r.was == name)).map_or(name, |r| r.now);
        self.groups
            .iter()
            .flat_map(|g| g.commands.iter())
            .find(|c| c.name == name)
    }

    /// The agent session a `tools/call` with `params` names in its
    /// `_meta` ([`crate::from`]). A call through the connectors' door names
    /// none: the set's mark says where it came from ([`ToolSet::mark`]).
    fn sender(&self, caller: &rpc::Caller, params: &Value) -> Option<crate::from::Session> {
        if caller.connector {
            return None;
        }
        params["_meta"]
            .get(crate::from::META)
            .and_then(|said| serde_json::from_value(said.clone()).ok())
    }

    /// Whether a `tools/call` with `params` says that the user pressed it in
    /// another app. A chat or an agent session cannot.
    fn by_user(&self, caller: &rpc::Caller, params: &Value) -> bool {
        !caller.connector
            && self.sender(caller, params).is_none()
            && params["_meta"][ahjo_core::view::BY_USER] == true
    }

    /// The chat a node says it passes this call on for ([`FOR_CHAT`]). A
    /// chat at the server's own door is who its token says, and a node
    /// takes nobody's word for it.
    fn passed_on_for(&self, caller: &rpc::Caller, params: &Value) -> Option<String> {
        if caller.connector || !matches!(self.server, Server::Product { .. }) {
            return None;
        }
        let name = params["_meta"][FOR_CHAT].as_str()?.trim();
        let is_name = !name.is_empty() && name.len() <= 200 && !name.contains(char::is_control);
        is_name.then(|| name.to_owned())
    }

    /// Runs `command` for `caller`, with `sender` as who sent its text. The
    /// record keeps `called`, the name the caller gave: an old one there
    /// says that a client still has it ([`ToolSet::renamed`]).
    async fn invoke(
        &self,
        caller: &rpc::Caller,
        sender: Option<crate::from::Session>,
        called: &str,
        command: &Command,
        mut args: Value,
    ) -> Result<Value, Error> {
        // The record keeps the arguments as the chat sent them, before any
        // mark and before the call has them.
        let sent = caller.connector.then(|| args.clone());
        let started = notice::Started::now();
        let id = notice::call_id();
        let here = match self.server {
            Server::Node => target(&self.node, &mut args),
            // One server, one instance: there is no other to name.
            Server::Product { .. } => Ok(()),
        };
        // A key among command_change's arguments is kept by this call,
        // before the mark, as one given to command_change itself.
        let here = here.and_then(|()| match command.name {
            sets::CHANGE => once::hoist(&mut args),
            _ => Ok(()),
        });
        let outcome = match here {
            Ok(()) => {
                let transport = match caller.transport {
                    "api" => Transport::App,
                    // One area asking another: the call it serves decides,
                    // so an agent's stays guarded and the app's does not.
                    "area" => transport().unwrap_or(Transport::App),
                    _ => Transport::Mcp,
                };
                // One area asking another keeps the chat's door, as it
                // keeps its transport.
                let connector =
                    caller.connector || (caller.transport == "area" && through_connectors());
                // Marked once the guard has kept the arguments as sent, so a
                // retry with the same key is the same call.
                let run = |mut args| {
                    self.mark(caller, command.name, &id, &mut args);
                    (command.call)(args)
                };
                let run = async move {
                    match &self.once {
                        Some(once) => once.run(command, args, run).await,
                        None => run(args).await,
                    }
                };
                let files = if caller.connector {
                    self.sets
                        .iter()
                        .find(|set| Some(set.name.as_str()) == caller.set.as_deref())
                        .and_then(|set| set.files.clone())
                } else {
                    connector_files()
                };
                let set = if caller.connector {
                    caller.set.clone()
                } else if caller.transport == "area" {
                    connector_set()
                } else {
                    None
                };
                let chat = match caller.transport {
                    "area" => chat(),
                    _ => self.chat(caller).or_else(chat),
                };
                let run = CONNECTOR_SET.scope(
                    set,
                    CONNECTOR.scope(
                        connector,
                        CONNECTOR_FILES
                            .scope(files, CHAT.scope(chat, crate::from::scope(sender, run))),
                    ),
                );
                TRANSPORT.scope(transport, run).await
            }
            Err(error) => Err(error),
        };
        call_log::record(
            self.server.name(),
            caller,
            command.name,
            self.node.as_str(),
            if outcome.is_ok() { "ok" } else { "failed" },
        );
        self.notice(
            caller,
            called,
            sent,
            notice::Call::ended(
                id,
                started,
                !command.effect.reads(),
                outcome.as_ref().map(Some).map_err(ToString::to_string),
            ),
        );
        outcome
    }

    /// Where else a tool is, for a client that asked a server without it.
    fn elsewhere(&self, reach: &Reach, tool: &str) -> String {
        let server = self
            .groups
            .iter()
            .find(|g| g.commands.iter().any(|c| c.name == tool))
            .map(|g| g.name);
        match (reach, server) {
            // The set leaves that area: its tools are another server's.
            (Reach::Set(at), Some(server)) if self.sets[*at].leaves.contains(&server) => {
                String::new()
            }
            (Reach::Set(at), Some(_)) if self.sets[*at].reaches_every() => {
                "; run it here with command_read or command_change".to_owned()
            }
            // A set that changes only through its own tools reaches the
            // reads through command_read, and no other change.
            (Reach::Set(at), Some(_)) => {
                let reads = self
                    .groups
                    .iter()
                    .flat_map(|g| &g.commands)
                    .any(|c| c.name == tool && c.effect.reads());
                if reads && self.sets[*at].tools.iter().any(|t| t.name == sets::READ) {
                    "; run it here with command_read".to_owned()
                } else {
                    "; this server does not run it".to_owned()
                }
            }
            (_, Some(server)) => format!("; it is on {PATH}/{server}"),
            (_, None) => String::new(),
        }
    }

    /// What `initialize` tells a client: which servers it reached, and the
    /// others it could; a tool set says its own.
    fn instructions(&self, reach: &Reach) -> String {
        if let Reach::Set(at) = reach {
            return self.sets[*at].instructions.clone();
        }
        let here = self.names(reach);
        let others: Vec<String> = self
            .groups
            .iter()
            .map(|g| g.name)
            .filter(|name| !here.contains(name))
            .map(|name| format!("{PATH}/{name}"))
            .collect();
        let mut text = self.server.introduction(&here);
        if !others.is_empty() {
            text.push_str(&format!(
                " Other areas are their own servers: {}.",
                others.join(", ")
            ));
        }
        text
    }
}

impl Set {
    /// Whether it has the tools that run any command.
    fn reaches_every(&self) -> bool {
        self.tools.iter().any(|t| t.name == sets::CHANGE)
    }
}

/// One tool as `tools/list` gives it: name, title, description, schema and
/// what it does ([`Effect`]) as MCP's annotations; its output schema with
/// `outputs`. An agent's client does not show a model the output schema,
/// so it is only weight there; the command line finds the two fields it
/// needs from it in `_meta` ([`TOML`], [`IMAGE`], [`OK`]).
fn tool(command: &Command, outputs: bool) -> Value {
    let mut schema = (command.schema)();
    // An empty `required` says nothing.
    if let Some(fields) = schema.as_object_mut()
        && fields
            .get("required")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    {
        fields.remove("required");
    }
    // Each hint whose default is wrong for it; `idempotentHint` is false
    // unless said, the others true.
    let mut annotations = match command.effect {
        Effect::Reads => json!({ "readOnlyHint": true }),
        effect => json!({
            "readOnlyHint": false,
            "destructiveHint": effect == Effect::Destroys,
        }),
    };
    if command.effect == Effect::Sets {
        annotations["idempotentHint"] = json!(true);
    }
    once::offer(command, &mut schema);
    annotations["openWorldHint"] = json!(command.open_world);
    let mut tool = json!({
        "name": command.name,
        "title": command.title(),
        "description": command.description,
        "inputSchema": schema,
        "annotations": annotations,
    });
    if outputs {
        tool["outputSchema"] = command.output_schema.as_ref().clone();
    }
    let mut meta = serde_json::Map::new();
    if let Some(field) = toml_field(&command.output_schema) {
        meta.insert(TOML.into(), field.into());
    }
    if let Some(field) = image_field(&command.output_schema) {
        meta.insert(IMAGE.into(), field.into());
    }
    if let Some(field) = marked(&command.output_schema, "x-ahjo-cli-ok") {
        meta.insert(OK.into(), field.into());
    }
    if !meta.is_empty() {
        tool["_meta"] = meta.into();
    }
    tool
}

/// The area `command_search` gives the tools of the server a set of the
/// config forwards.
const FORWARDED: &str = "forwarded";

/// What a `tools/list` request's `_meta` sets true to have every tool's
/// output schema, as a test or a client that reads them does.
pub const OUTPUTS: &str = "ahjo/outputs";

/// What a `tools/list` request's `_meta` sets true to have the old names that
/// still answer, each with the tool's name now, under this key of the result's
/// `_meta`: a node that forwards the server knows them by it.
pub const RENAMED: &str = "ahjo/renamed";

/// What a `tools/call` request's `_meta` names the chat by whose call a node
/// passes on to the server it forwards ([`chat`]).
pub const FOR_CHAT: &str = "ahjo/chat";

/// The output field a tool's `_meta` names as a TOML document, which the
/// command line writes as it is.
pub const TOML: &str = "ahjo/toml";
/// The output field a tool's `_meta` names as its image ([`image_field`]).
pub const IMAGE: &str = "ahjo/image";

/// The output field a tool's `_meta` names as whether what it did holds
/// (relay apply's `valid`): the command line prints the answer and exits 1
/// when it is false.
pub const OK: &str = "ahjo/ok";

/// The output field marked `x-ahjo-cli-toml`: a TOML document.
pub(crate) fn toml_field(output_schema: &Value) -> Option<&str> {
    marked(output_schema, "x-ahjo-cli-toml")
}

/// The output field whose schema sets `mark` true.
fn marked<'a>(output_schema: &'a Value, mark: &str) -> Option<&'a str> {
    output_schema["properties"]
        .as_object()?
        .iter()
        .find_map(|(name, spec)| (spec[mark] == true).then_some(name.as_str()))
}

/// The output field a command answers as MCP image content: the one its
/// output schema marks `x-ahjo-image`, an object of `mime_type` and base64
/// `data`. `tools/call` gives it as an image after the text and in the
/// structured result, and leaves it out of the text; the command line puts
/// it back.
pub fn image_field(output_schema: &Value) -> Option<&str> {
    output_schema["properties"]
        .as_object()?
        .iter()
        .find_map(|(name, spec)| (spec["x-ahjo-image"] == true).then_some(name.as_str()))
}

/// Takes `node` out of a call's arguments: this node unless they name
/// another, which this node cannot reach.
fn target(node: &NodeId, args: &mut Value) -> Result<(), Error> {
    let named = args.as_object_mut().and_then(|args| args.remove("node"));
    match named {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(wanted)) if wanted == node.as_str() => Ok(()),
        Some(Value::String(wanted)) => Err(crate::serve::elsewhere(&wanted)),
        Some(_) => Err(Error::new("invalid_argument", "node is a string")),
    }
}

/// The instructions and the tools of every area, or which name two tools have.
fn together(offered: Vec<AgentTools>) -> Result<(String, Vec<Command>, Vec<Renamed>), Error> {
    let mut instructions = Vec::new();
    let mut tools: Vec<Command> = Vec::new();
    let mut renamed = Vec::new();
    for area in offered {
        renamed.extend_from_slice(area.renamed);
        instructions.push(area.instructions);
        for tool in area.tools {
            if tools.iter().any(|have| have.name == tool.name) {
                let message = format!("two of the tools for agents are called {}", tool.name);
                return Err(Error::new("area_conflict", message));
            }
            tools.push(tool);
        }
    }
    Ok((instructions.join("\n\n"), tools, renamed))
}

#[cfg(test)]
mod tests {
    use ahjo_core::commands::{ViewOpen, ViewShow};

    use super::*;

    #[test]
    fn two_areas_offer_agents_no_tool_of_the_same_name() {
        let show = || {
            Command::for_request(Effect::Reads, |_: ViewShow| async {
                Err(Error::new("unused", ""))
            })
        };
        let open = || {
            Command::for_request(Effect::Sets, |_: ViewOpen| async {
                Err(Error::new("unused", ""))
            })
        };
        let area = |instructions: &str, tools| AgentTools {
            instructions: instructions.into(),
            tools,
            renamed: &[],
        };
        let both = together(vec![area("One.", vec![show()]), area("Two.", vec![open()])]);
        let (instructions, tools, _) = both.ok().unwrap();
        assert_eq!((instructions.as_str(), tools.len()), ("One.\n\nTwo.", 2));
        let same = together(vec![area("", vec![show()]), area("", vec![show()])]);
        assert_eq!(same.err().unwrap().code, "area_conflict");
    }
}
