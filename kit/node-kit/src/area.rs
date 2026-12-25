//! What a node area plugs into (ARCHITECTURE.md, Areas register themselves):
//! its routes, the frames it owns on the socket, and its commands, each of
//! which is both an MCP tool and an `ahjo <noun> <verb>`.

use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ahjo_core::{Error, TypedCommand, commands::Unset};
use axum::Router;
use axum::http::StatusCode;
use schemars::{JsonSchema, generate::SchemaSettings};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{Provided, Setup};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Builds an area from the node's setup, once, when the node starts. The
/// binary lists it in the area's [`crate::Listing`] (`build: &build`); an
/// area whose config section says `enabled = false` is not built. A test
/// may list a closure that holds its fakes.
pub type Build = &'static (dyn Fn(&Setup) -> anyhow::Result<Built> + Send + Sync);

/// What a [`Build`] answers. Areas are built in two steps, so their order in
/// the binary's list never matters: each is built and fills the interfaces it
/// provides ([`Setup::provided`]); then those that use what others provide
/// finish, reading those interfaces.
pub enum Built {
    /// The area, which uses nothing another area provides.
    Now(Arc<dyn Area>),
    /// How the area finishes once every area is built.
    Then(Finish),
}

/// The second step of building an area: given what areas provide.
pub type Finish = Box<dyn FnOnce(&Provided) -> anyhow::Result<Arc<dyn Area>> + Send>;

impl Built {
    pub fn now(area: impl Area) -> anyhow::Result<Built> {
        Ok(Built::Now(Arc::new(area)))
    }

    pub fn then(
        finish: impl FnOnce(&Provided) -> anyhow::Result<Arc<dyn Area>> + Send + 'static,
    ) -> anyhow::Result<Built> {
        Ok(Built::Then(Box::new(finish)))
    }
}

/// A built area. What it is called and the frame kinds it owns are in its
/// [`crate::Listing`].
pub trait Area: Send + Sync + 'static {
    fn routes(&self) -> Router {
        Router::new()
    }

    fn commands(&self) -> Vec<Command> {
        Vec::new()
    }

    /// The MCP server whose own tools a tool set may forward in place of
    /// this area's commands ([`crate::mcp::ToolSet::forward`]), as the
    /// brain area names the brain's bridge.
    fn upstream(&self) -> Option<Arc<crate::mcp::Upstream>> {
        None
    }

    /// What a product's server offers the user's agents over MCP
    /// ([`crate::mcp::AGENT`]): the area's work under names and in answers
    /// made for a model, in place of its commands. A node offers its tool
    /// sets instead.
    fn agent_tools(&self) -> Option<AgentTools> {
        None
    }

    /// Its side of one client's socket, for frames of its listed kinds;
    /// `None` for an area with no frames.
    fn channel(&self, _client: Client) -> Option<Box<dyn Channel>> {
        None
    }

    /// What needs a person, a line each, for a product's `/api/health`.
    /// Every command asks for that first, so it answers from memory.
    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    /// The settings its config leaves out that something it serves refuses
    /// without, for `area_list`. None: all it serves works as configured.
    fn unset(&self) -> Vec<Unset> {
        Vec::new()
    }

    /// Stops what it runs, as the node stops.
    fn stop(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// An area's tools for agents ([`Area::agent_tools`]).
#[derive(Clone)]
pub struct AgentTools {
    /// What an agent is told when it connects. Its first 512 characters stand
    /// on their own, as a client may show no more.
    pub instructions: String,
    /// Each is named as the agent calls it.
    pub tools: Vec<Command>,
    /// Old names of these tools, which answer and are not listed.
    pub renamed: &'static [crate::mcp::Renamed],
}

/// One client's socket, as an area sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Client {
    /// Unique among this node's connections.
    pub id: u64,
}

/// An area's side of one socket. Dropped when the client goes.
pub trait Channel: Send {
    /// A frame from the client, of one of the area's kinds.
    fn receive(&mut self, frame: Vec<u8>) -> BoxFuture<'_, ()>;

    /// The next frame to push to the client: pending while there is none,
    /// `None` once the channel has ended, which closes the socket. It must
    /// be cancel-safe: the node drops it whenever another channel or the
    /// client is first.
    fn next(&mut self) -> BoxFuture<'_, Option<Vec<u8>>>;
}

type Call = dyn Fn(Value) -> BoxFuture<'static, Result<Value, Error>> + Send + Sync;

/// What running a command does to the node and what it reaches, declared
/// with the command: an MCP client reads it as the tool's annotations
/// (ChatGPT asks before every call of a tool that does not only read).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Only reads: changes nothing.
    Reads,
    /// Adds or changes something, and doing it again does it again.
    Writes,
    /// Changes something to the state the arguments name, so doing it
    /// again changes nothing more.
    Sets,
    /// Deletes, ends or overwrites something that cannot be had back.
    Destroys,
}

impl Effect {
    /// Whether it changes nothing.
    pub fn reads(self) -> bool {
        self == Effect::Reads
    }

    /// Its word in what lists commands: reads, writes, sets or destroys.
    pub fn word(self) -> &'static str {
        match self {
            Effect::Reads => "reads",
            Effect::Writes => "writes",
            Effect::Sets => "sets",
            Effect::Destroys => "destroys",
        }
    }
}

/// One definition behind an MCP tool `noun_verb` and the CLI's
/// `ahjo noun verb`.
#[derive(Clone)]
pub struct Command {
    /// `noun_verb`: a noun, then a verb of one or more words, joined by
    /// single underscores.
    pub name: &'static str,
    pub effect: Effect,
    /// It reaches beyond this machine (GitHub, a remote), not only the
    /// node and its files.
    pub open_world: bool,
    pub description: Cow<'static, str>,
    /// The arguments' JSON Schema, asked for each time the tools are listed,
    /// so it may offer what the node has now.
    pub schema: Arc<dyn Fn() -> Value + Send + Sync>,
    pub output_schema: Arc<Value>,
    pub call: Arc<Call>,
    /// Refuses arguments it would not take whole, running nothing.
    pub(crate) understands: fn(&Value) -> Result<(), Error>,
    pub(crate) error_status: fn(&Error) -> Option<StatusCode>,
    /// Left out of what `command_search` finds ([`Command::unsearched`]).
    pub(crate) unsearched: bool,
    /// What a cancel of a call with these arguments does
    /// ([`Command::on_cancel`]).
    pub(crate) cancelled: Option<Arc<dyn Fn(Value) + Send + Sync>>,
}

impl Command {
    /// Derives the tool schemas from its request and response types. The
    /// request is an object, with its first doc line naming what it does.
    /// An area's command is [`Command::for_request`], tied to its
    /// contract's type, so a name cannot drift from the type callers use; a
    /// name given here is for the kit's own tools.
    pub(crate) fn typed<Input, Output, F, Fut>(
        name: &'static str,
        effect: Effect,
        handler: F,
    ) -> Self
    where
        Input: DeserializeOwned + JsonSchema,
        Output: Serialize + JsonSchema,
        F: Fn(Input) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Output, Error>> + Send + 'static,
    {
        let settings = SchemaSettings::draft2020_12().with(|settings| {
            settings.inline_subschemas = true;
            settings.meta_schema = None;
        });
        let mut input = Value::from(
            settings
                .clone()
                .into_generator()
                .into_root_schema_for::<Input>(),
        );
        // As typed_arguments holds every command to, whatever its type says.
        input["additionalProperties"] = false.into();
        let output = settings
            .for_serialize()
            .into_generator()
            .into_root_schema_for::<Output>();
        // The doc's first paragraph, its wrapped lines joined: a first line
        // alone cut issue_link's "read as" mid-sentence.
        let description = input["description"]
            .as_str()
            .and_then(|doc| doc.split("\n\n").next())
            .map(|paragraph| paragraph.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let fields: Vec<String> = input["properties"]
            .as_object()
            .into_iter()
            .flat_map(|properties| properties.keys().cloned())
            .collect();
        let output_schema: Arc<Value> = Arc::new(output.into());
        #[cfg(feature = "check-outputs")]
        let published = output_schema.clone();
        Self {
            name,
            effect,
            open_world: false,
            description: Cow::Owned(description),
            schema: Arc::new(move || input.clone()),
            output_schema,
            call: Arc::new(move |args| {
                let pending = typed_arguments(args, &fields).map(&handler);
                #[cfg(feature = "check-outputs")]
                let published = published.clone();
                Box::pin(async move {
                    let answer = serde_json::to_value(pending?.await?).map_err(|error| {
                        Error::new("internal", format!("cannot encode {name} output: {error}"))
                    })?;
                    #[cfg(feature = "check-outputs")]
                    check_output(name, &published, &answer);
                    Ok(answer)
                })
            }),
            understands: understood::<Input>,
            error_status: |_| None,
            unsearched: false,
            cancelled: None,
        }
    }

    /// Defines a command using the request shared with app callers.
    pub fn for_request<C, F, Fut>(effect: Effect, handler: F) -> Self
    where
        C: TypedCommand + JsonSchema,
        C::Output: JsonSchema,
        F: Fn(C) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<C::Output, Error>> + Send + 'static,
    {
        Self::typed(C::NAME, effect, handler)
    }

    /// A command under a name no contract type gives, for tests that make
    /// commands up.
    #[cfg(feature = "named-commands")]
    pub fn named<Input, Output, F, Fut>(name: &'static str, effect: Effect, handler: F) -> Self
    where
        Input: DeserializeOwned + JsonSchema,
        Output: Serialize + JsonSchema,
        F: Fn(Input) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Output, Error>> + Send + 'static,
    {
        Self::typed(name, effect, handler)
    }

    /// Supplies the HTTP status for an area's own error codes.
    pub fn with_error_status(mut self, status: fn(&Error) -> Option<StatusCode>) -> Self {
        self.error_status = status;
        self
    }

    /// Leaves it out of what `command_search` finds: plumbing an app calls,
    /// which an agent does not ask for. It stays a tool and a verb.
    pub fn unsearched(mut self) -> Self {
        self.unsearched = true;
        self
    }

    /// Runs `cancel` with a call's arguments when its caller cancels it, for
    /// a command whose work may go on when the caller only leaves: one called
    /// with a `key`. Any other call ends with its connection.
    pub fn on_cancel<Input: DeserializeOwned>(
        mut self,
        cancel: impl Fn(Input) + Send + Sync + 'static,
    ) -> Self {
        self.cancelled = Some(Arc::new(move |arguments| {
            // Arguments the command would refuse began nothing.
            if let Ok(input) = serde_json::from_value(arguments) {
                cancel(input);
            }
        }));
        self
    }

    /// Marks it as reaching beyond this machine.
    pub fn open_world(mut self) -> Self {
        self.open_world = true;
        self
    }

    /// What a person reads for it: its words, as `ahjo` takes them
    /// (`session_list` is "Session list").
    pub fn title(&self) -> String {
        let mut words = self.name.replace('_', " ");
        if let Some(first) = words.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        words
    }
}

/// Stops the process when `answer` is not what `name` publishes, naming
/// where and the rule: a test's node must not answer outside its contract,
/// and a stop is the one failure no caller can take for an ordinary error
/// or ignore. With `AHJO_CHECKED_OUTPUTS` naming a file, each checked
/// command's name is added to it as a line, so a run can say which
/// commands its tests reached.
#[cfg(feature = "check-outputs")]
fn check_output(name: &str, published: &Value, answer: &Value) {
    if let Some(path) = std::env::var_os("AHJO_CHECKED_OUTPUTS") {
        use std::io::Write;
        let added = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut file| file.write_all(format!("{name}\n").as_bytes()));
        if let Err(error) = added {
            panic!("check-outputs: adding to {}: {error}", path.display());
        }
    }
    if let Err(mismatch) = crate::conforms::conforms(published, answer) {
        let answer = answer.to_string();
        let shown: String = answer.chars().take(4000).collect();
        eprintln!(
            "check-outputs: {name} answered outside its output schema {mismatch}\nanswer: {shown}"
        );
        std::process::abort();
    }
}

/// `args` as an `Input`, and the fields left over, at any depth. (serde
/// buffers a flattened or untagged type, and hides what is left over inside
/// one.)
fn read_whole<Input: DeserializeOwned>(
    args: &Value,
) -> (Result<Input, serde_json::Error>, Vec<String>) {
    let mut unknown = Vec::new();
    let read = serde_ignored::deserialize(args, |path| {
        // It writes the step into an `Option` as `?`.
        unknown.push(path.to_string().replace("?.", ""));
    });
    (read, unknown)
}

/// Whether `args` read as an `Input` with no field left over, at any depth.
fn understood<Input: DeserializeOwned>(args: &Value) -> Result<(), Error> {
    let (read, unknown) = read_whole::<Input>(args);
    let why = match read {
        Err(error) => error.to_string(),
        Ok(_) if unknown.is_empty() => return Ok(()),
        Ok(_) => format!("unknown arguments: {}", unknown.join(", ")),
    };
    Err(Error::new("invalid_argument", why))
}

/// Check the keys before deserializing so an unknown key is always named,
/// even when a required argument is missing too. One left over further in,
/// as in a list of edits, is refused as well.
fn typed_arguments<Input: DeserializeOwned>(
    args: Value,
    fields: &[String],
) -> Result<Input, Error> {
    let invalid = |why: String| {
        let accepted = if fields.is_empty() {
            "none".to_owned()
        } else {
            fields.join(", ")
        };
        Error::new(
            "invalid_argument",
            format!("{why}; accepted fields: {accepted}"),
        )
    };
    let object = args
        .as_object()
        .ok_or_else(|| invalid("arguments must be an object".into()))?;
    let unknown: Vec<_> = object
        .keys()
        .filter(|key| !fields.contains(key))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(invalid(format!(
            "unknown arguments: {}",
            unknown.join(", ")
        )));
    }
    let (read, unknown) = read_whole(&args);
    let read = read.map_err(|error| invalid(error.to_string()))?;
    if !unknown.is_empty() {
        return Err(invalid(format!(
            "unknown arguments: {}",
            unknown.join(", ")
        )));
    }
    Ok(read)
}
