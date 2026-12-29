//! The desks this app answers for, and what it keeps of its own. A desk is
//! on Ahjo Desk's server ([`ahjo`]), at a path of its address, or on the
//! program before it ([`before`]), one server for each desk: its address
//! says which, and nothing outside this module knows. Either server
//! validates every answer, keeps it, and passes it on to Beads and the
//! brain, so the app does none of that.

mod ahjo;
mod before;

use ahjo::At;
pub use ahjo::{attached_name, forget, keep, kept};

use crate::model::{Answer, Ask};
use ahjo_app_kit::Error;
use ahjo_app_kit::connection::{ConnectionEdit, ConnectionListed};
use ahjo_app_kit::link::http;
use ahjo_app_kit::link::server::{MAYBE_SENT, Product, is_away};
pub use ahjo_app_kit::link::server::{OLDER, off, runtime};
use ahjo_app_kit::profile::{App, Profile};
use ahjo_app_kit::settings_file::SettingsFile;
use ahjo_desk_contract::{Discussion, StoredRef, TypedCommand};
pub use ahjo_desk_contract::{Outcome, Telling};
use ahjo_terminals_contract::commands::SessionSend;
pub use ahjo_terminals_contract::{
    HALF_WRITTEN, NO_AGENT, NOT_SUBMITTED, PANE_INPUT_BLOCKED as TAKES_NOTHING,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// One desk: a name to show and where its server listens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    #[serde(default)]
    pub name: String,
    pub url: String,
    /// The project's repository on the desk's host, as `/api/desks` names
    /// it: where its status is found in the register. Empty for a desk
    /// given by its address.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
}

impl Place {
    /// `Name=http://host:port` or a bare URL.
    pub fn parse(s: &str) -> Self {
        match s.split_once('=') {
            Some((name, url)) if !name.contains("://") => Self {
                name: name.trim().into(),
                url: url.trim().trim_end_matches('/').into(),
                repo: String::new(),
            },
            _ => Self {
                name: String::new(),
                url: s.trim().trim_end_matches('/').into(),
                repo: String::new(),
            },
        }
    }
}

/// What the app keeps (`desk.json`): the desks it starts from and how he
/// set it up. What it does not know of the file is kept as it reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub desks: Vec<Place>,
    /// The theme's direction by its key; empty, the one chosen in Ahjo
    /// Swarm.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub theme: String,
    /// Which asks come first in the waiting list.
    pub order: Order,
    /// Enter sends; Shift+Enter starts a new line. Otherwise Enter starts
    /// a new line and Ctrl+Enter sends.
    pub enter_sends: bool,
    /// Tell the asking agent's session when an answer is sent, through
    /// Ahjo Swarm's node.
    pub tell_session: bool,
    /// The list of asks put away, for the answer's and the picture's room.
    pub fold_list: bool,
    /// How an ask's pictures are shown: one with the strip, or all in one
    /// view (AH88).
    pub pictures: Pictures,
    /// The list's and the answer's widths as he dragged their edges; none,
    /// a share of the window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list_w: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub talk_w: Option<f32>,
    /// How tall his marks and words in the answer stand before they
    /// scroll, as he dragged the answer's top edge; none, a share of the
    /// window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_h: Option<f32>,
    /// The node that reaches the sessions; empty, the one Ahjo Swarm
    /// talks to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub node: String,
    /// The launcher's agent a fresh session for an answer runs, by its id
    /// (`claude-code`, `codex`); empty, the launcher's first.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub agent: String,
    /// The desks he turned on or off, by their address. One not named here
    /// is shown unless its project is paused or retired in the register.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub shown: std::collections::BTreeMap<String, bool>,
    /// The connections he has been told of, each said once
    /// (`connections`).
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub told: std::collections::BTreeSet<String>,
    /// The answers whose offer to be told again, or to another session, he
    /// closed, as `aside_line` names them, while their desk keeps the telling.
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub aside: std::collections::BTreeSet<String>,
    /// The window's title, read at the start; empty, the profile's own
    /// ([`title`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// An `.ico` file the window shows as its icon on Windows, read at the
    /// start; a relative path is read from this file's folder. Empty, the
    /// program's own.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// The name his words go by on the desks (`WisQi`): the author the
    /// desk server writes on a comment he sends, and the name a session
    /// hears his answers under. Empty, a session hears of "the user", and
    /// no comment is taken for his.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// The command a session reads and takes an ask with (`desk`), as
    /// `<command> show <id>` and `<command> take <id>`. Empty, what Desk
    /// types into a session names no command.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub desk_command: String,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            desks: vec![],
            theme: String::new(),
            order: Order::default(),
            enter_sends: false,
            tell_session: true,
            fold_list: false,
            pictures: Pictures::default(),
            list_w: None,
            talk_w: None,
            answer_h: None,
            node: String::new(),
            agent: String::new(),
            shown: Default::default(),
            told: Default::default(),
            aside: Default::default(),
            title: String::new(),
            icon: String::new(),
            user: String::new(),
            desk_command: String::new(),
            rest: Default::default(),
        }
    }
}

/// How an ask's pictures are shown, switched on the surface (AH88).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pictures {
    /// One at a time, the rest on the strip under it.
    #[default]
    One,
    /// Every picture in one view, each opened by a click or Enter.
    All,
}

/// How the waiting list is ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Order {
    /// The newest first (AH51: the default).
    #[default]
    Newest,
    /// The longest waiting first.
    Oldest,
    /// The quickest to answer first, then the longest waiting: each answer
    /// frees an agent, and the quick ones free the most soonest.
    Quickest,
    /// Each project's asks together, under its world's head, the projects
    /// in the order of their desks; the newest first within each.
    ByProject,
}

impl Order {
    pub const ALL: [Order; 4] = [
        Order::Newest,
        Order::Oldest,
        Order::Quickest,
        Order::ByProject,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Order::Newest => "Newest first",
            Order::Oldest => "Oldest first",
            Order::Quickest => "Quickest first",
            Order::ByProject => "By project",
        }
    }
}

impl Config {
    /// The node that reaches the sessions: as set here, else Ahjo Swarm's.
    pub fn node(&self) -> String {
        if !self.node.trim().is_empty() {
            return self.node.trim().trim_end_matches('/').to_string();
        }
        ahjo_app_kit::settings::swarm()
            .map(|s| s.node)
            .unwrap_or_else(|| ahjo_app_kit::settings::DEFAULT_NODE.into())
            .trim_end_matches('/')
            .to_string()
    }

    /// Who answered, as a session hears it: his name on the desks, else
    /// "the user".
    pub fn who(&self) -> &str {
        match self.user.trim() {
            "" => "the user",
            user => user,
        }
    }

    /// Whether `author` is his name on the desks.
    pub fn is_his(&self, author: &str) -> bool {
        let user = self.user.trim();
        !user.is_empty() && author == user
    }

    /// The command a session reads an ask with, if one is set.
    fn command(&self) -> Option<&str> {
        Some(self.desk_command.trim()).filter(|c| !c.is_empty())
    }
}

/// The main Desk's settings: `AHJO_DESK_CONFIG`, else `desk.json` beside
/// Ahjo Swarm's `app.json` (`%APPDATA%\Ahjo`, `$XDG_CONFIG_HOME/ahjo`). A
/// profile's are in a folder beside it (`Profile::settings`).
pub fn config_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AHJO_DESK_CONFIG") {
        return Some(p.into());
    }
    ahjo_app_kit::settings::path().map(|p| p.with_file_name("desk.json"))
}

/// His unsent answers and marks, beside `desk.json` at `config`, so closing
/// the window loses none of them.
pub fn drafts_path(config: &std::path::Path) -> PathBuf {
    config.with_file_name("desk-drafts.json")
}

/// A file of the Desk's own at `path` that could not be read or written.
fn file_error(code: &str, path: &std::path::Path, e: impl std::fmt::Display) -> Error {
    Error::new(code, format!("{}: {e}", path.display()))
}

/// The drafts kept at `path`; none when it was never written.
pub fn read_drafts(
    path: &std::path::Path,
) -> Result<std::collections::HashMap<crate::answer::DraftKey, crate::answer::Draft>, Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            crate::answer::kept(&text).map_err(|e| file_error("drafts_unreadable", path, e.message))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(file_error("drafts_unreadable", path, e)),
    }
}

/// Writes the drafts whole, so a window closed mid-write leaves the last
/// whole file rather than half of one.
pub fn write_drafts(path: &std::path::Path, text: &str) -> Result<(), Error> {
    let fail = |e: std::io::Error| file_error("file_unwritable", path, e);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let part = path.with_extension("json.part");
    std::fs::write(&part, text).map_err(fail)?;
    std::fs::rename(&part, path).map_err(fail)
}

/// The folder of the desks as last read, beside `desk.json` at `config`:
/// they are shown while their home cannot be reached.
pub fn read_path(config: &std::path::Path) -> PathBuf {
    config.with_file_name("desk-read")
}

/// The whole app's size once zoomed here (`zoom::app`), beside `desk.json`
/// at `config`: the Desk opens at Ahjo Swarm's until it has its own.
pub fn size_path(config: &std::path::Path) -> PathBuf {
    config.with_file_name("desk-size.json")
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    size: Option<u16>,
}

/// The size kept at `path`; none when it was never written.
pub fn read_size(path: &std::path::Path) -> Result<Option<u16>, Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<Kept>(&text)
            .map(|k| k.size)
            .map_err(|e| file_error("size_unreadable", path, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(file_error("size_unreadable", path, e)),
    }
}

/// Keeps `size` at `path`, whole.
pub fn write_size(path: &std::path::Path, size: u16) -> Result<(), Error> {
    write_drafts(path, &json(&Kept { size: Some(size) }))
}

/// The Desk as its profiles name it: `desk-profiles/<name>/desk.json`, `ahjo-desk-<name>`.
pub const APP: App = App {
    id: "desk",
    title: "Ahjo Desk",
};

/// The window's title: as its settings name it, else its profile's.
pub fn title(config: &Config, profile: &Profile) -> String {
    match config.title.trim() {
        "" => profile.title(&APP),
        title => title.into(),
    }
}

/// The icon file the settings at `settings` name, read from their folder
/// when relative; none when they name none.
pub fn icon_path(config: &Config, settings: &std::path::Path) -> Option<PathBuf> {
    let icon = config.icon.trim();
    let folder = settings.parent().unwrap_or(std::path::Path::new(""));
    (!icon.is_empty()).then(|| folder.join(icon))
}

/// What the command line asks for:
/// `ahjo-desk [--profile <name>] [--desk [Name=]<url>]...`.
pub struct Launch {
    pub profile: Profile,
    /// The settings file it keeps; none when it keeps nothing.
    pub settings: Option<PathBuf>,
    /// The desks `--desk` names.
    pub given: Vec<Place>,
    /// Why it keeps nothing: a command line it does not read, which would
    /// otherwise open on the main Desk's files.
    pub refused: Option<Error>,
}

impl Launch {
    /// The command line, its settings beside `config_path`'s.
    pub fn read(args: &[String]) -> Self {
        Self::read_in(args, config_path())
    }

    /// The command line `args`, with the main Desk's settings at `main`
    /// (`AHJO_DESK_CONFIG` moves a profile's with them). A word it does not
    /// read, such as a mistyped `--profile`, or a profile that names none,
    /// opens a window that keeps nothing and says so.
    pub fn read_in(args: &[String], main: Option<PathBuf>) -> Self {
        let read = || -> Result<(Profile, Vec<Place>), Error> {
            let mut profile = None;
            let mut given = vec![];
            let mut words = args.iter();
            while let Some(word) = words.next() {
                let value = |w: Option<&String>| {
                    w.filter(|v| !v.starts_with("--")).cloned().ok_or_else(|| {
                        Error::new("argument_unread", format!("{word} needs a value"))
                    })
                };
                match word.as_str() {
                    "--desk" => given.push(Place::parse(&value(words.next())?)),
                    "--profile" if profile.is_none() => {
                        profile = Some(Profile::named(&value(words.next())?)?)
                    }
                    _ => {
                        return Err(Error::new(
                            "argument_unread",
                            format!(
                                "{word:?} is not read: the Desk takes --profile <name> once and \
                                 --desk [Name=]<url>. Nothing is kept until it starts with those"
                            ),
                        ));
                    }
                }
            }
            Ok((profile.unwrap_or(Profile::Main), given))
        };
        match read() {
            Ok((profile, given)) => Launch {
                settings: main.map(|m| profile.settings(&APP, &m)),
                profile,
                given,
                refused: None,
            },
            Err(e) => Launch {
                profile: Profile::Main,
                settings: None,
                given: vec![],
                refused: Some(e),
            },
        }
    }
}

/// What the Desk starts from: its settings as `desk.json` keeps them (a
/// file that does not read is set aside, and said), and the desks it
/// opens on.
pub struct Loaded {
    pub config: SettingsFile<Config>,
    pub places: Vec<Place>,
    pub notice: Option<Error>,
}

/// The settings `launch` names, and its desks (`load_in`).
pub fn load(launch: &Launch) -> Loaded {
    load_in(launch, std::env::var("AHJO_DESK_DESKS").ok())
}

/// The settings `launch` names, and the desks it opens on: those `--desk`
/// names, else for a profile its file's, else `desks` (`AHJO_DESK_DESKS`,
/// comma separated), else the file's. A profile does not take
/// `AHJO_DESK_DESKS`, which is the same for every window of the session,
/// so it opens on its own desks alone; nor does a refused launch, which
/// opens on none.
pub fn load_in(launch: &Launch, desks: Option<String>) -> Loaded {
    let (config, notice) = SettingsFile::<Config>::load(launch.settings.clone());
    let places = match (desks, &launch.profile) {
        _ if !launch.given.is_empty() => launch.given.clone(),
        (Some(list), Profile::Main) if launch.refused.is_none() => list
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(Place::parse)
            .collect(),
        _ => config.desks.clone(),
    };
    Loaded {
        config,
        places,
        notice: launch.refused.clone().or(notice),
    }
}

/// `value` as the JSON a request carries: plain data always writes.
fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("plain data writes as JSON")
}

/// A request to `who` at `base`: its body, or the server's words for why
/// not.
async fn request(
    who: Product,
    base: &str,
    method: &str,
    path: &str,
    body: Option<String>,
    within: Duration,
) -> Result<Vec<u8>, Error> {
    let body_ref = body.as_ref().map(|b| ("application/json", b.as_bytes()));
    let (status, bytes) = http::send(base, method, path, &[], body_ref, within)
        .await
        .map_err(|e| who.no_answer(&e))?;
    if (200..300).contains(&status) {
        Ok(bytes)
    } else {
        Err(Error::new("refused", http::error_text(status, &bytes)))
    }
}

const DESK: Product = Product {
    name: "desk",
    title: "Ahjo Desk",
    who: "the desk",
    unsure: "look before answering again",
};

/// Ahjo Swarm's node, which starts sessions and knows them.
const NODE: Product = Product {
    name: "swarm",
    title: "Ahjo Swarm",
    who: "Ahjo Swarm's node",
    unsure: "look before doing it again",
};

/// Why a desk's asks were not read.
#[derive(Clone, Debug, PartialEq)]
pub enum Unread {
    /// Nothing answered: the desk is not running or not reachable from here.
    Away(Error),
    /// The desk answered, but not with its asks.
    Wrong(Error),
    /// No desk but a server of many, each at an address of its own: these.
    Many(Vec<Listed>),
}

impl From<Error> for Unread {
    fn from(error: Error) -> Self {
        if is_away(&error) {
            Unread::Away(error)
        } else {
            Unread::Wrong(error)
        }
    }
}

/// A desk on another project, as `/api/desks` names it: `port` is where
/// it listens on its own host, `url` where other machines reach it (empty
/// from a desk older than that).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Listed {
    pub name: String,
    pub port: u16,
    pub url: String,
    pub repo: String,
}

/// A desk's world as it gives it (`/api/world`): what the Desk wears
/// around that project's asks. Colours are `#rrggbb` (`selection` may be
/// `#rrggbbaa`); `ground` is the surface the answer stands on, `bg` the
/// window's deeper ground and `light` the world's own light. `display`
/// and `reading` are type families, the first installed one used.
/// `paintings` names the places (`tile`, `band`, `row1`..`row3`, `stage`)
/// `/api/world/painting/<place>` has a picture for. A project that
/// declares no world gives its name alone; what it leaves out keeps the
/// theme's. `air` names what moves over its painting (`air::Air`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct WorldGiven {
    pub name: String,
    pub bg: String,
    pub ground: String,
    pub raised: String,
    pub line: String,
    pub ink: String,
    pub text2: String,
    pub dim: String,
    pub selection: String,
    pub light: String,
    pub display: Vec<String>,
    pub display_weight: Option<u16>,
    pub reading: Vec<String>,
    pub read: Option<f32>,
    pub title: Option<f32>,
    pub name_size: Option<f32>,
    pub name_track: Option<f32>,
    pub name_upper: bool,
    pub paintings: Vec<String>,
    pub air: String,
}

/// The listed desks the app does not know yet, as places it reaches them
/// at. A desk named on loopback runs on this machine, where every desk's
/// own port answers; from another machine a desk is reached at its listed
/// `url`, or on `base`'s host at its port when it lists none. A desk in
/// `known` by either address is left out, so a configured desk and its
/// listed twin show once.
pub fn siblings(base: &str, listed: &[Listed], known: &[&str]) -> Vec<Place> {
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    let host = rest.split('/').next().unwrap_or(rest);
    let host = match host.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    };
    let here = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
    let mut seen: Vec<String> = known.iter().map(|u| u.to_string()).collect();
    let mut found = Vec::new();
    for d in listed {
        let own = (d.port != 0).then(|| format!("{scheme}://{host}:{}", d.port));
        let given = d.url.trim().trim_end_matches('/');
        let url = match (&own, given) {
            (Some(own), _) if here || given.is_empty() => own.clone(),
            (_, "") => continue,
            (_, given) => given.to_string(),
        };
        let twins: Vec<String> = [Some(url.clone()), own, Some(given.to_string())]
            .into_iter()
            .flatten()
            .filter(|t| !t.is_empty())
            .collect();
        if twins.iter().any(|t| seen.iter().any(|k| same_place(k, t))) {
            continue;
        }
        seen.extend(twins);
        found.push(Place {
            name: d.name.clone(),
            url,
            repo: d.repo.clone(),
        });
    }
    found
}

/// Two addresses of the same desk (`localhost` is `127.0.0.1`).
pub fn same_place(a: &str, b: &str) -> bool {
    let norm = |u: &str| {
        u.trim_end_matches('/')
            .replace("://localhost", "://127.0.0.1")
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// Calls `tool` on the node at `node` (its MCP) and answers with what the
/// tool gave, or the node's words for why not.
async fn call(
    node: &str,
    tool: &str,
    arguments: serde_json::Value,
    within: Duration,
) -> Result<serde_json::Value, Error> {
    let params = serde_json::json!({"name": tool, "arguments": arguments});
    call_with(node, tool, params, within).await
}

/// As [`call`], with all the call's `params`.
async fn call_with(
    node: &str,
    tool: &str,
    params: serde_json::Value,
    within: Duration,
) -> Result<serde_json::Value, Error> {
    let body = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params,
    });
    let bytes = request(NODE, node, "POST", "/mcp", Some(json(&body)), within).await?;
    let v: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| NODE.unreadable("answer", e))?;
    if let Some(e) = v.get("error") {
        let words = e["message"].as_str().unwrap_or("the node refused");
        return Err(Error::new("refused", words));
    }
    // A tool that failed answers with its error, as JSON, for its words.
    let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
    if v["result"]["isError"].as_bool() == Some(true) {
        let said: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
        let code = said["code"].as_str().unwrap_or("not_done");
        let words = said["message"].as_str().unwrap_or(text);
        let words = if words.is_empty() {
            "the node did not do it"
        } else {
            words
        };
        return Err(Error::new(code, words));
    }
    match v["result"].get("structuredContent") {
        Some(value) => Ok(value.clone()),
        None => serde_json::from_str(text).map_err(|e| NODE.unreadable(tool, e)),
    }
}

/// Types `note` into session `session` through the node at `node` and
/// presses Enter (the node's `session_send`), only while an agent runs there:
/// it is refused with [`NO_AGENT`] otherwise. One it was given `once` already
/// with the same words, and took, it does not type again, as long as it
/// remembers: not after its restart.
pub async fn tell(
    node: String,
    session: String,
    note: String,
    once: Option<String>,
) -> Result<(), Error> {
    send(&node, session, note, true, once).await
}

/// How a note goes to a session where he has something half written. Only his
/// own press chooses one, and the node takes the Enter only as his.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Beside {
    /// Behind his words, and all of it is sent.
    Sent,
    /// Behind his words, for him to send.
    Pasted,
}

/// Puts `note` behind what he has half written in the session `to`, and sends
/// both if he chose that.
pub async fn tell_beside(
    node: String,
    to: Running,
    note: String,
    beside: Beside,
) -> Result<(), Error> {
    // He may press long after the offer came, and a tmux server started anew
    // gives its ids out again.
    let live = live(node.clone()).await?;
    let is_it = |it: &Running| it.id == to.id && it.created == to.created;
    if !live.sessions.iter().any(is_it) {
        if live.is_partial {
            let words = "the node cannot say now whether it runs";
            return Err(Error::new(UNLISTED, words));
        }
        return Err(Error::new("not_running", "it does not run now"));
    }
    send(&node, to.id.clone(), format!("\n\n{note}"), false, None).await?;
    if beside == Beside::Pasted {
        return Ok(());
    }
    // An agent can miss an Enter that comes right behind a paste.
    tokio::time::sleep(Duration::from_millis(crate::tokens::PASTE_SETTLES_MS)).await;
    let enter = serde_json::json!({
        "name": SessionSend::NAME,
        "arguments": sending(to.id, String::new(), true),
        "_meta": { ahjo_app_kit::view::BY_USER: true },
    });
    let entered = call_with(&node, SessionSend::NAME, enter, SEND_WITHIN).await;
    // The note is in there by now, whatever kept the Enter out.
    entered
        .map(drop)
        .map_err(|_| Error::new(NOT_SUBMITTED, "it is in the message box, not sent"))
}

/// Whether `e` says that he has something half written there.
pub fn is_half_written(e: &Error) -> bool {
    e.code == TAKES_NOTHING && e.message.contains(HALF_WRITTEN)
}

/// How long the node has to take a note.
const SEND_WITHIN: Duration = Duration::from_secs(10);

/// `text` for the agent in `session`, and nothing for a shell.
fn sending(session: String, text: String, enter: bool) -> SessionSend {
    SessionSend {
        session,
        text,
        pane: None,
        enter: Some(enter),
        agent_only: Some(true),
        issue: None,
    }
}

async fn send(
    node: &str,
    session: String,
    text: String,
    enter: bool,
    once: Option<String>,
) -> Result<(), Error> {
    let mut arguments = serde_json::json!(sending(session, text, enter));
    if let Some(once) = once {
        arguments["idempotency_key"] = once.into();
    }
    match call(node, SessionSend::NAME, arguments, SEND_WITHIN).await {
        // It refuses what it does not know, and nothing is sent.
        Err(e) if e.code == "invalid_argument" && e.message.contains("agent_only") => {
            let words = "the node is older than this Desk and cannot keep a note out of a shell: \
                         upgrade Ahjo there";
            Err(Error::new(OLDER, words))
        }
        sent => sent.map(drop),
    }
}

/// Whether `e` says that the node was away or is too old, and that it typed
/// nothing.
pub fn is_unsent(e: &Error) -> bool {
    e.code == OLDER || (is_away(e) && !may_have_arrived(e))
}

/// Whether a note that failed with `e` may be in its session all the same.
pub fn may_have_arrived(e: &Error) -> bool {
    [MAYBE_SENT, NOT_SUBMITTED].contains(&e.code.as_str())
}

/// The code of an app that did not find the session to send to.
pub const UNLISTED: &str = "unlisted";

/// What came of a note that failed with `e`: only what surely typed nothing is
/// tried again without his word.
pub fn outcome(e: &Error) -> Outcome {
    match is_unsent(e) || [TAKES_NOTHING, NO_AGENT, UNLISTED].contains(&e.code.as_str()) {
        true => Outcome::NotSent,
        false => Outcome::Unsure,
    }
}

/// What names the `note` on his answer to `ask` for `session`, so that the node
/// types it there once. `created`: when that began, as a tmux server started
/// anew gives its ids out again.
pub fn once(ask: &Ask, session: &str, created: i64, note: &str) -> String {
    use std::hash::{Hash, Hasher};
    // One text to a name: with another, the node would refuse it.
    let mut words = std::hash::DefaultHasher::new();
    note.hash(&mut words);
    let at = ask.answer.as_ref().map_or("", |answer| &answer.at);
    let (id, round, words) = (&ask.id, ask.round, words.finish());
    let named = format!("desk note {id} r{round} {at} {words:x} to {created} {session}");
    named.chars().take(200).collect()
}

/// A session running on a node: its id there, which it is sent to by, and its
/// name.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub id: String,
    pub created: i64,
    pub name: String,
    /// It asks him something, which an Enter would answer.
    pub asks: bool,
    /// An agent that the node knows runs in it. In a shell, as its agent
    /// leaves one behind, a note would run as a command.
    pub runs_agent: bool,
}

/// The sessions running on a node.
#[derive(Debug, Default)]
pub struct Live {
    pub sessions: Vec<Running>,
    /// A tmux server there could not be listed, or the node, just started, has
    /// not read yet what a session runs: one that is not among these may run
    /// all the same. What the node last knew of that server's sessions is left
    /// out, as nothing reaches them now.
    pub is_partial: bool,
}

impl Live {
    /// The session an ask came from, when it certainly runs here. Of one that
    /// says which it was, its name proves nothing: another may bear it now.
    pub fn asker(&self, session: &str, tmux: Option<&crate::model::Tmux>) -> Option<&Running> {
        // On another Unix user's tmux server the node's id is `$3@alice`,
        // and the session itself knows `$3`.
        let own = |it: &Running| it.id.split('@').next().unwrap_or_default().to_owned();
        let is_it = |it: &&Running| match tmux {
            Some(tmux) => own(it) == tmux.id && it.created == tmux.created,
            None => it.name == session,
        };
        let mut found = self.sessions.iter().filter(is_it);
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }

    /// The names of the sessions that run an agent.
    pub fn agents(&self) -> Vec<String> {
        let agents = self.sessions.iter().filter(|it| it.runs_agent);
        agents.map(|it| it.name.clone()).collect()
    }
}

/// The sessions running on the node at `node`.
pub async fn live(node: String) -> Result<Live, Error> {
    let listed = call(
        &node,
        "session_list",
        serde_json::json!({}),
        Duration::from_secs(10),
    )
    .await?;
    let unlisted = listed["unlisted"].as_array();
    let unlisted: Vec<&serde_json::Value> = unlisted.into_iter().flatten().collect();
    // The node's own server has no user, in both lists.
    let is_away = |s: &serde_json::Value| unlisted.iter().any(|it| it["user"] == s["user"]);
    let runs_agent = |s: &serde_json::Value| s["harness"] != "none";
    // It says both once it has read the session.
    let is_unread = |s: &serde_json::Value| !runs_agent(s) && s["created"].is_null();
    let running = |s: &serde_json::Value| {
        Some(Running {
            id: s["id"].as_str()?.to_owned(),
            created: s["created"].as_i64().unwrap_or_default(),
            name: s["name"].as_str()?.to_owned(),
            asks: s["state"] == "needs-input",
            runs_agent: runs_agent(s),
        })
    };
    let sessions = listed["sessions"].as_array();
    let sessions: Vec<&serde_json::Value> = sessions.into_iter().flatten().collect();
    Ok(Live {
        is_partial: !unlisted.is_empty() || sessions.iter().any(|s| is_unread(s)),
        sessions: (sessions.into_iter())
            .filter(|s| !is_away(s) && !is_unread(s))
            .filter_map(running)
            .collect(),
    })
}

/// A project on the node: its folder, its name and the prefix of its
/// issues' ids, as its Beads store says.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub path: String,
    pub name: String,
    pub prefix: String,
}

/// The node's projects whose stores name their issues' prefix.
pub async fn projects(node: String) -> Result<Vec<Project>, Error> {
    let listed = call(
        &node,
        "project_list",
        serde_json::json!({}),
        Duration::from_secs(30),
    )
    .await?;
    Ok(listed["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some(Project {
                path: p["path"].as_str()?.to_owned(),
                name: p["name"].as_str()?.to_owned(),
                prefix: p["prefix"].as_str()?.to_owned(),
            })
        })
        .collect())
}

/// Each project on the node at `node` that is paused or retired in the
/// register, by its folder, with that word.
pub async fn statuses(node: String) -> Result<Vec<(String, String)>, Error> {
    let listed = call(
        &node,
        "project_list",
        serde_json::json!({ "retired": true }),
        Duration::from_secs(10),
    )
    .await?;
    Ok(listed["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let status = p["status"].as_str()?;
            Some((p["path"].as_str()?.to_owned(), status.to_owned()))
        })
        .collect())
}

/// The project `issue` belongs to: the one whose prefix its id starts
/// with (`ctx` for `ctx-rhn`), the longest where two would.
pub fn project_of<'a>(issue: &str, projects: &'a [Project]) -> Option<&'a Project> {
    projects
        .iter()
        .filter(|p| !p.prefix.is_empty())
        .filter(|p| {
            issue
                .strip_prefix(&p.prefix)
                .is_some_and(|rest| rest.starts_with('-'))
        })
        .max_by_key(|p| p.prefix.len())
}

/// The live session that works on the asks of the project with `prefix`,
/// other than `gone`: the one tied to its most lately changed ask. One
/// session per project, so that is where its answers go.
pub fn owner(asks: &[Ask], prefix: &str, gone: &str, live: &[String]) -> Option<String> {
    let of_project = |bead: &str| {
        bead.strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('-'))
    };
    asks.iter()
        .filter(|a| of_project(&a.bead) && !a.session.is_empty() && a.session != gone)
        .filter(|a| live.contains(&a.session))
        .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
        .map(|a| a.session.clone())
}

/// The node's launcher's agents, by id, in its order: a launch that names
/// none starts the first.
pub async fn harnesses(node: String) -> Result<Vec<String>, Error> {
    let listed = call(
        &node,
        "launcher_list",
        serde_json::json!({}),
        Duration::from_secs(10),
    )
    .await?;
    Ok(listed["harnesses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| h["id"].as_str().map(str::to_owned))
        .collect())
}

/// The agent a fresh session runs: the one Settings name, else the
/// launcher's first. A named one the launcher lacks is refused, never
/// swapped for another.
pub fn agent_for(set: &str, harnesses: &[String]) -> Result<String, String> {
    let set = set.trim();
    if set.is_empty() {
        return harnesses
            .first()
            .cloned()
            .ok_or_else(|| "the node's launcher has no agent to start".into());
    }
    if harnesses.iter().any(|h| h == set) {
        Ok(set.to_owned())
    } else {
        Err(format!(
            "the agent Settings name, {set}, is not in the node's launcher ({})",
            harnesses.join(", ")
        ))
    }
}

/// A harness's id as words: `claude-code` is Claude Code.
pub fn agent_name(id: &str) -> String {
    id.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The line that starts what Desk types into a session, so it reads as
/// coming from Ahjo Desk and not as Perttu's own words (/srv/AGENTS.md,
/// Messages between agents).
pub fn from_line(config: &Config, ask: &Ask) -> String {
    let bead = if ask.bead.trim().is_empty() {
        String::new()
    } else {
        format!(" · {}", ask.bead.trim())
    };
    format!(
        "[from Ahjo Desk · {}'s answer to {}{bead}]",
        config.who(),
        ask.id
    )
}

/// Starts a coding agent in `folder` on the node at `node` with `brief`,
/// owning `issue`, and answers with its session's name. `key` makes a
/// second press start nothing more: the node answers it with the first.
pub async fn launch(
    node: String,
    folder: String,
    harness: String,
    brief: String,
    issue: String,
    key: String,
) -> Result<String, Error> {
    let mut arguments =
        serde_json::json!({"folder": folder, "brief": brief, "idempotency_key": key});
    arguments["harness"] = harness.into();
    if !issue.trim().is_empty() {
        arguments["issue"] = issue.into();
    }
    let launched = call(&node, "session_launch", arguments, Duration::from_secs(120)).await?;
    launched["name"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| NODE.unreadable("launch", "it named no session"))
}

/// A session started for an issue, or for one under it, as Close work
/// leaves it: ended (or, only checked, one that would be), or staying.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkSession {
    pub session: String,
    pub name: String,
    pub ends: bool,
    /// Why it stays; empty for one that ends.
    pub why: String,
}

/// What is asked of the sessions started for an issue.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    /// Only to say which would end.
    Check,
    /// To end these, and no others.
    Only(Vec<String>),
}

/// Ends the sessions started for `issue` on the node (its
/// `issue_end_work`), or only says which would end.
pub async fn end_work(node: String, issue: String, end: End) -> Result<Vec<WorkSession>, Error> {
    let arguments = match end {
        End::Check => serde_json::json!({"ref": issue, "check": true}),
        End::Only(these) => serde_json::json!({"ref": issue, "only": these}),
    };
    // The node gives itself 95 s to read the store and end them.
    let within = Duration::from_secs(100);
    let got = call(&node, "issue_end_work", arguments, within).await?;
    let odd = |what: &str| NODE.unreadable("list of sessions", what);
    got["sessions"]
        .as_array()
        .ok_or_else(|| odd("it named none"))?
        .iter()
        .map(|s| {
            let word = |k: &str| s[k].as_str().map(str::to_owned);
            Ok(WorkSession {
                session: word("session").ok_or_else(|| odd("one has no id"))?,
                name: word("name").ok_or_else(|| odd("one has no name"))?,
                ends: match s["outcome"].as_str() {
                    Some("ended" | "would_end") => true,
                    Some("stays") => false,
                    _ => return Err(odd("one says neither that it ends nor that it stays")),
                },
                why: word("why").unwrap_or_default(),
            })
        })
        .collect()
}

/// Whether the node at `node` is there: the device it runs on.
pub async fn node_health(node: String) -> Result<String, Error> {
    let bytes = request(
        NODE,
        &node,
        "GET",
        "/api/health",
        None,
        Duration::from_secs(5),
    )
    .await?;
    let v: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| NODE.unreadable("answer", e))?;
    match v["status"].as_str() {
        Some("ok") => Ok(v["device"].as_str().unwrap_or("").to_string()),
        _ => Err(Error::new("not_a_node", "that is not an Ahjo node")),
    }
}

/// The note an agent's session gets when he answers its ask.
pub fn note(config: &Config, ask: &Ask) -> String {
    let mut words = format!(
        "{} Desk: {} answered {}{} ({}).",
        from_line(config, ask),
        config.who(),
        ask.id,
        given_in(ask),
        said(ask)
    );
    if let Some(command) = config.command() {
        words.push_str(&format!(" Read it with: {command} show {}", ask.id));
    }
    words
}

/// What a session that takes over an answered ask is told: by a note,
/// when it already works on the ask's project, else as its brief. Its
/// session `gone` is no more, so this one owns the ask now.
pub fn handover(config: &Config, ask: &Ask, gone: &str) -> String {
    let mut words = format!(
        "{}\nDesk: {} answered {} \"{}\"{} ({}). The session that asked it, {gone}, is gone, so the ask is yours now.",
        from_line(config, ask),
        config.who(),
        ask.id,
        ask.title,
        given_in(ask),
        said(ask)
    );
    let comment = ask.answer.as_ref().map(|a| a.comment.trim()).unwrap_or("");
    if !comment.is_empty() {
        words.push_str(&format!("\n\nThe answer: {comment}"));
    }
    words.push_str(&match config.command() {
        Some(command) => format!(
            "\n\nRead the ask and the whole answer with `{command} show {id}`, run `{command} take {id}` here so the desk ties it to this session, then carry on with the work it was for.",
            id = ask.id
        ),
        None => "\n\nRead the ask and the whole answer on the desk, then carry on with the work it was for.".into(),
    });
    words
}

/// The hand-over for a session that is already running: on one line, as
/// every note, so a line break never submits part of it.
pub fn handover_note(config: &Config, ask: &Ask, gone: &str) -> String {
    handover(config, ask, gone)
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where he gave his answer, when that was not here.
fn given_in(ask: &Ask) -> String {
    let via = ask.answer.as_ref().and_then(|a| a.via.as_deref());
    via.map_or_else(String::new, |via| {
        format!(
            " on {}",
            via.split_whitespace().collect::<Vec<_>>().join(" ")
        )
    })
}

/// His answer in a few words, with how many marks he made on the media and
/// how many files came with it: his words may be only there.
fn said(ask: &Ask) -> String {
    let on_media = ask.marks.iter().filter(|mark| !mark.on_text());
    let marks = ahjo_desk_contract::marks_counted(on_media.map(|mark| mark.kind == "pin"));
    let files = ask.answer.as_ref().and_then(files_with);
    let is_wordless = |a: &Answer| a.verdict == "marks" && a.comment.trim().is_empty();
    if ask.answer.as_ref().is_some_and(is_wordless) {
        // Those on a document's words are read there.
        let only = marks
            .as_ref()
            .map_or("marks only".into(), |marks| format!("marks only ({marks})"));
        match (ask.marks.is_empty(), &files) {
            (false, Some(files)) => return format!("{only}, {files}"),
            (false, None) => return only,
            (true, Some(files)) => return files.clone(),
            (true, None) => {}
        }
    }
    let files = files.map_or_else(String::new, |files| format!(", {files}"));
    let marks = marks.map_or_else(String::new, |marks| format!(" + {marks}"));
    ask.answer
        .as_ref()
        .map(|a| match a.verdict.as_str() {
            "pick" => format!("picked {}", a.options.join(", ")),
            "accept" => "looks good".into(),
            "acknowledge" => "done; the check passed".into(),
            "send back" => "sent it back".into(),
            "elsewhere" => "answered elsewhere".into(),
            "grill" => format!(
                "answered {} of {} questions",
                a.answers.len(),
                ask.questions.len()
            ),
            _ => "answered in words".into(),
        })
        .unwrap_or_else(|| "answered".into())
        + &marks
        + &files
}

/// `with 2 files`, or `with 1 picture` when no file has a name of its own.
fn files_with(answer: &Answer) -> Option<String> {
    let all = &answer.attachments;
    let word = match all.iter().any(|file| file.name.is_some()) {
        true => "file",
        false => "picture",
    };
    match all.len() {
        0 => None,
        1 => Some(format!("with 1 {word}")),
        count => Some(format!("with {count} {word}s")),
    }
}

// ---- A desk, whichever server keeps it ----

/// Every ask of the desk at `base`.
pub async fn asks(base: String) -> Result<Vec<Ask>, Unread> {
    match At::of(&base) {
        Some(at) => at.asks().await,
        None => match before::asks(base.clone()).await {
            // The program before has its asks there, so this is not it.
            Ok(None) => match ahjo::desks(&base).await? {
                Some(listed) => Err(Unread::Many(listed)),
                None => {
                    let what = format!("what answers at {base} is no desk");
                    Err(Unread::Wrong(Error::new("not_a_desk", what)))
                }
            },
            read => read.map(Option::unwrap_or_default),
        },
    }
}

/// The desks beside the one at `base`, as its server lists them.
pub async fn desks(base: String) -> Result<Vec<Listed>, Error> {
    match At::of(&base) {
        Some(at) => Ok(ahjo::desks(at.server).await?.unwrap_or_default()),
        None => before::desks(base).await,
    }
}

/// The server a desk's address is on, when it is Ahjo Desk's own; the
/// program before it has no connections.
pub fn server(base: &str) -> Option<&str> {
    At::of(base).map(|at| at.server)
}

/// What the desk server at `server` is connected to.
pub async fn connections(server: String) -> Result<Vec<ConnectionListed>, Error> {
    ahjo::connections(&server).await
}

/// Turns the connection of the desk server at `server` on or off.
pub async fn connect(server: String, change: ConnectionEdit) -> Result<(), Error> {
    ahjo::connect(&server, &change).await
}

/// The desk's world.
pub async fn world(base: String) -> Result<WorldGiven, Error> {
    match At::of(&base) {
        Some(at) => at.world().await,
        None => before::world(base).await,
    }
}

/// Done on a hands job: the desk runs its check on `out/`; a pass
/// answers the ask, and the change feed says how it came out.
/// He is told through an app, when that is `to_tell`, as [`answer`] says.
pub async fn done(
    base: String,
    id: String,
    round: u32,
    words: String,
    to_tell: bool,
) -> Result<(), Error> {
    match At::of(&base) {
        Some(at) => at.done(id, round, words, to_tell).await,
        None => before::done(base, id, round, words).await,
    }
}

/// Sends a file to go with the answer to ask `id`; one without a name is
/// a picture.
pub async fn attach(
    base: String,
    id: String,
    bytes: Vec<u8>,
    name: Option<String>,
) -> Result<crate::model::Attached, Error> {
    match At::of(&base) {
        Some(at) => at.attach(bytes, name).await,
        None => before::attach(base, id, bytes, name).await,
    }
}

/// Ties an ask to `session`: the one its agent works in now. Answers with
/// the ask as it now is.
pub async fn tie(base: String, id: String, session: String) -> Result<Ask, Error> {
    match At::of(&base) {
        Some(at) => at.tie(id, session).await,
        None => before::tie(base, id, session).await,
    }
}

/// The desk's code for an answer that would take the place of a stored one he
/// was not shown.
pub const STORED_CHANGED: &str = "stored_changed";

/// Answers an ask, in place of the stored answer he has `seen`, by its change;
/// the desk answers with the ask as it now is. `marks` go with it when he
/// changed them: the whole list, refused with the answer when the ask moved on
/// since the revision beside them. An app is `to_tell` the session that asked:
/// the desk keeps that with the answer ([`untold`]).
pub async fn answer(
    base: String,
    id: String,
    payload: serde_json::Value,
    seen: i64,
    marks: Option<(&[crate::model::Mark], u64)>,
    to_tell: bool,
) -> Result<Ask, Error> {
    if let Some(at) = At::of(&base) {
        return at.answer(id, payload, seen, marks, to_tell).await;
    }
    // That program takes them apart.
    if let Some((marks, revision)) = marks {
        before::save_marks(base.clone(), id.clone(), marks, revision).await?;
    }
    before::answer(base, id, payload).await
}

/// An answer he stored on a desk and has not sent. No agent hears of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Stored {
    /// The ask.
    pub id: String,
    /// The round it answers.
    pub round: u32,
    /// Which storing this is: one stored again has another.
    pub change: i64,
    pub answer: Answer,
    pub marks: Vec<crate::model::Mark>,
    /// Why it cannot be sent as it is.
    pub refused: Option<String>,
}

/// What became of stored answers that were to be sent.
#[derive(Debug, Default)]
pub struct SentStored {
    /// Each desk's address, and the ask as it now is.
    pub sent: Vec<(String, Ask)>,
    /// The desk's address, the ask's id and why.
    pub refused: Vec<(String, String, String)>,
}

/// Whether the desk at `base` stores answers: the program before Ahjo Desk's
/// server does not.
pub fn stores(base: &str) -> bool {
    At::of(base).is_some()
}

/// The answers stored on the desk at `base`, as its last read had them.
pub fn stored(base: &str) -> Vec<Stored> {
    At::of(base).map(At::stored).unwrap_or_default()
}

/// Stores an answer without sending it, in place of the stored one he has
/// `seen`, by its change.
pub async fn store_answer(
    base: String,
    id: String,
    payload: serde_json::Value,
    marks: &[crate::model::Mark],
    seen: i64,
) -> Result<Stored, Error> {
    match At::of(&base) {
        Some(at) => at.store_answer(id, payload, marks, seen).await,
        None => Err(Error::new("cannot_store", "this desk stores no answers")),
    }
}

/// Stored answers as he was shown them: the desk's address, the ask and the
/// storing.
pub type Shown = (String, String, i64);

/// `asked` for each server they are on.
fn by_server(asked: &[Shown]) -> BTreeMap<String, Vec<StoredRef>> {
    let mut all: BTreeMap<String, Vec<StoredRef>> = BTreeMap::new();
    for (base, id, change) in asked {
        if let Some(at) = At::of(base) {
            let its = all.entry(at.server.to_owned()).or_default();
            its.push(at.stored_ref(id, *change));
        }
    }
    all
}

/// Sends the stored answers `asked`, each to the agent that asked, whose
/// session an app is `to_tell` ([`untold`]). What a
/// server that does not answer has stays stored, with why.
pub async fn send_stored(asked: Vec<Shown>, to_tell: bool) -> SentStored {
    let mut all = SentStored::default();
    for (server, asks) in by_server(&asked) {
        match ahjo::send_stored(&server, asks.clone(), to_tell).await {
            Ok(done) => {
                all.sent.extend(done.sent);
                all.refused.extend(done.refused);
            }
            Err(e) => {
                let why =
                    |it: StoredRef| (format!("{server}/{}", it.desk), it.id, e.message.clone());
                all.refused.extend(asks.into_iter().map(why));
            }
        }
    }
    all
}

/// Drops the stored answers `asked` without sending them.
pub async fn drop_stored(asked: Vec<Shown>) -> Result<(), Error> {
    for (server, asks) in by_server(&asked) {
        ahjo::drop_stored(&server, asks).await?;
    }
    Ok(())
}

/// Tells the session `to` on `node` of the stored answers `asked` as his
/// thinking, in one message, `beside` his half-written words if he chose that.
/// They stay stored, and one that could not be told is forgotten.
pub async fn discuss(
    node: String,
    to: Running,
    asked: Vec<Shown>,
    note: String,
    beside: Option<Beside>,
) -> Result<(), Error> {
    let (mut begun, mut texts) = (vec![], vec![]);
    let mut told = Ok(());
    for (server, asks) in by_server(&asked) {
        match ahjo::discuss(&server, asks, &to.name, &note).await {
            Ok(it) => {
                begun.push((server, it.discussion.id));
                texts.extend(it.text);
            }
            Err(e) => {
                told = Err(e);
                break;
            }
        }
    }
    if told.is_ok() {
        let text = texts.join("\n\n");
        told = match beside {
            None => tell(node, to.id, text, None).await,
            Some(beside) => tell_beside(node, to, text, beside).await,
        };
    }
    if told.as_ref().is_err_and(|e| !may_have_arrived(e)) {
        for (server, id) in begun {
            // It says only what was shared, which nothing waits for.
            if let Err(e) = ahjo::drop_discussion(&server, id).await {
                log::warn!("a discussion that was not told stays recorded: {e}");
            }
        }
    }
    told
}

/// What to tell the session of a discussion begun on the browser page, when
/// this app is the one to tell it.
pub async fn take_discussion(base: String, id: i64) -> Result<Option<String>, Error> {
    match At::of(&base) {
        Some(at) => ahjo::take_discussion(at.server, id).await,
        None => Ok(None),
    }
}

/// Its session could not be told: nothing was shared.
pub async fn drop_discussion(base: String, id: i64) -> Result<(), Error> {
    match At::of(&base) {
        Some(at) => ahjo::drop_discussion(at.server, id).await,
        None => Ok(()),
    }
}

/// An ask whose session is still to be told of an answer.
#[derive(Clone, Debug)]
pub struct Untold {
    pub id: String,
    pub round: u32,
    pub session: String,
    pub tmux: Option<crate::model::Tmux>,
    pub telling: Telling,
    /// Why an unsure one is, when the app that told it said.
    pub why: String,
    /// What names the doubt of an unsure one, for his word to tell it again.
    pub claim: String,
}

/// How the settings name an answer to an ask of the desk at `base`.
pub fn aside_line(base: &str, id: &str, round: u32) -> String {
    format!("{base} {id} r{round}")
}

/// Whether the desk at `base` keeps whom to tell of an answer, until it is
/// told: the program before Ahjo Desk's server does not.
pub fn keeps_tellings(base: &str) -> bool {
    At::of(base).is_some()
}

/// The ask as the desk at `base` has it now.
pub async fn ask(base: String, id: String) -> Result<Ask, Error> {
    match At::of(&base) {
        Some(at) => at.ask(id).await,
        None => Err(Error::new("unknown_desk", "this desk keeps no tellings")),
    }
}

/// The asks of the desk at `base` whose session is still to be told of his
/// answer, and the sessions to be told what he wants to discuss with them,
/// begun on the browser page.
pub async fn untold(base: String) -> Result<(Vec<Untold>, Vec<Discussion>), Error> {
    match At::of(&base) {
        Some(at) => at.untold().await,
        None => Ok((vec![], vec![])),
    }
}

/// A telling that this app took on: nobody else tells it for some minutes, and
/// it is to be [ended](Self::end) by then.
#[derive(Clone, Debug)]
pub struct Taken {
    /// The ask as it is now.
    pub ask: Ask,
    /// What names it on the desk.
    pub claim: String,
    base: String,
}

impl Taken {
    /// Says how it `ended`; whether it was this app's to end still, as far as
    /// the desk says: another answer may have taken the place of the one told. A desk that does not hear so has the user asked
    /// once the minutes are over, which is why it is told more than once.
    pub async fn end(&self, ended: &Result<(), Error>) -> bool {
        let (outcome, why) = match ended {
            Ok(()) => (Outcome::Told, String::new()),
            Err(e) => (outcome(e), e.message.clone()),
        };
        let Some(at) = At::of(&self.base) else {
            return true;
        };
        for wait in [0, 500, 3_000] {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            let (id, claim) = (self.ask.id.clone(), self.claim.clone());
            let ended = at.end_telling(id, claim, outcome, why.clone()).await;
            if let Ok(stood) = ended {
                return stood;
            }
        }
        true
    }
}

/// Takes it on to tell the session of the ask `id` of his answer to `round`,
/// unless another app has or it is told. One that the session may have heard
/// is given only to tell it `again`, on his word: for the claim it had then.
pub async fn take_telling(
    base: String,
    id: String,
    round: u32,
    again: Option<String>,
) -> Result<Option<Taken>, Error> {
    let Some(at) = At::of(&base) else {
        return Ok(None);
    };
    let taken = at.take_telling(id, round, again).await?;
    Ok(taken.map(|(ask, claim)| Taken { ask, base, claim }))
}

/// Drops an open ask: it leaves his list, with `comment` when he wrote
/// one. No session is told of it. A round posted since is not dropped; the
/// program before Ahjo Desk's server cannot tell.
pub async fn drop_ask(base: String, id: String, round: u32, comment: String) -> Result<Ask, Error> {
    let comment = comment.trim().to_owned();
    match At::of(&base) {
        Some(at) => at.drop_ask(id, round, comment).await,
        None => before::drop_ask(base, id, comment).await,
    }
}

/// Follows a desk while `live` holds `generation`: `changed` is called at
/// each change it reports, and when it stops or starts answering. Its asks are
/// read at each change, or, unless `reads`, the changes only counted.
pub async fn follow(
    base: String,
    live: Arc<AtomicU64>,
    generation: u64,
    reads: bool,
    changed: impl Fn() + Send + 'static,
) {
    let Some(at) = At::of(&base) else {
        // The program before Ahjo Desk keeps nothing to be told.
        if reads {
            before::follow(base, live, generation, changed).await;
        }
        return;
    };
    let mut answers = true;
    let mut seen = at.last_read();
    while live.load(Ordering::Relaxed) == generation {
        if reads {
            seen = at.last_read();
        }
        let now = at.changed(&mut seen).await;
        // Whoever follows since hears of it.
        if live.load(Ordering::Relaxed) != generation {
            return;
        }
        if now == Ok(true) || now.is_ok() != answers {
            changed();
        }
        answers = now.is_ok();
        // A change is read by then, so that the next wait is for the next.
        let pause = match now {
            Ok(true) => Duration::from_millis(250),
            Ok(false) => continue,
            Err(_) => Duration::from_secs(5),
        };
        tokio::time::sleep(pause).await;
    }
}

/// Where one of an ask's media is, whole or as the desk's JPEG preview
/// (pictures only).
pub fn media_url(base: &str, ask: &str, round: u32, media: &str, small: bool) -> String {
    match At::of(base) {
        Some(at) => at.media_url(ask, round, media, small),
        None => before::media_url(base, ask, round, media, small),
    }
}

/// Where a file attached to an answer to `ask` is.
pub fn attachment_url(base: &str, ask: &str, id: &str) -> String {
    match At::of(base) {
        Some(at) => at.attachment_url(id),
        None => format!("{base}/attachment/{ask}/{id}"),
    }
}

/// Where the desk has its world's painting for `place`, as the desk names
/// it, or the clip of its stage.
pub fn painting_url(base: &str, place: &str) -> String {
    match At::of(base) {
        Some(at) => at.painting_url(place),
        None => format!("{base}/api/world/painting/{place}"),
    }
}

/// The bytes of what a desk shows at `url`.
pub async fn media(url: String) -> Result<Vec<u8>, Error> {
    const WITHIN: Duration = Duration::from_secs(120);
    let split = |url: &str| {
        let start = url.find("://").map_or(0, |at| at + 3);
        let path = url[start..].find('/').map_or(url.len(), |at| start + at);
        (url[..path].to_owned(), url[path..].to_owned())
    };
    let (server, mut path) = split(&url);
    // A page's own file stands where its name says: one step from where the
    // ask names it.
    for _ in 0..2 {
        let mut answer = http::open(&server, &path, &[], WITHIN)
            .await
            .map_err(|e| DESK.no_answer(&e))?;
        if let (302, Some(to)) = (answer.status, answer.header("location")) {
            path = to.to_owned();
            continue;
        }
        let bytes = (answer.up_to(usize::MAX).await).map_err(|e| {
            Error::new(
                "no_answer",
                format!("{} did not send it whole: {e}", DESK.who),
            )
        })?;
        return match answer.status {
            200..300 => Ok(bytes),
            status => Err(Error::new("refused", http::error_text(status, &bytes))),
        };
    }
    Err(Error::new(
        "refused",
        format!("{} sends {url} in circles", DESK.who),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_keep_what_they_do_not_know_and_start_as_he_would_want() {
        let c: Config = serde_json::from_str("{}").unwrap();
        assert!(c.tell_session && !c.enter_sends && c.order == Order::Newest);
        let text =
            r#"{"desks":[{"url":"http://h:1"}],"theme":"nord","order":"oldest","later":{"x":1}}"#;
        let c: Config = serde_json::from_str(text).unwrap();
        assert_eq!((c.theme.as_str(), c.order), ("nord", Order::Oldest));
        let back: serde_json::Value = serde_json::to_value(&c).unwrap();
        assert_eq!(
            back["later"]["x"], 1,
            "a setting from a later Desk survives"
        );
        assert_eq!(back["desks"][0]["url"], "http://h:1");
        let c = Config {
            node: " http://127.0.0.1:7310/ ".into(),
            ..Config::default()
        };
        assert_eq!(c.node(), "http://127.0.0.1:7310");
    }

    #[test]
    fn the_note_says_who_answered_what_and_how_to_read_it() {
        let ask: Ask = serde_json::from_str(
            r#"{"id":"AQ7","kind":"decide","status":"answered","session":"aq-lead","answer":{"verdict":"pick","options":["B"]}}"#,
        )
        .unwrap();
        let landmass = Config {
            desk_command: "desk".into(),
            ..Config::default()
        };
        let n = note(&landmass, &ask);
        assert!(
            n.contains("AQ7") && n.contains("picked B") && n.contains("desk show AQ7"),
            "{n}"
        );
        assert!(!n.contains('\n'), "one line, so Enter sends it whole");
    }

    #[test]
    fn a_desk_is_named_or_bare() {
        assert_eq!(
            Place::parse("Korpi=http://127.0.0.1:8778/"),
            Place {
                name: "Korpi".into(),
                url: "http://127.0.0.1:8778".into(),
                repo: String::new(),
            }
        );
        assert_eq!(Place::parse("http://127.0.0.1:8774").name, "");
        let listed = [
            Listed {
                name: "Korpi".into(),
                port: 8778,
                ..Listed::default()
            },
            Listed {
                name: "Broken".into(),
                ..Listed::default()
            },
        ];
        let found = siblings("http://100.64.0.7:8774", &listed, &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "http://100.64.0.7:8778");
        assert!(same_place(
            "http://localhost:8778/",
            "http://127.0.0.1:8778"
        ));
        assert_eq!(
            media_url("http://h:1", "KQ3", 2, "m1", true),
            "http://h:1/thumb/KQ3/r2/m1"
        );
    }
}

#[cfg(test)]
mod sibling_tests {
    use super::*;

    /// What a desk behind a tailnet proxy lists: each desk listens on its
    /// own port and is reached from other machines at another.
    fn listed() -> Vec<Listed> {
        [("Ahjo", 8782, 18782), ("Korpi", 8778, 18778)]
            .map(|(name, port, outside)| Listed {
                name: name.into(),
                port,
                url: format!("http://desks.example:{outside}/"),
                repo: String::new(),
            })
            .to_vec()
    }

    #[test]
    fn from_another_machine_a_desk_is_reached_at_its_listed_url_and_shows_once() {
        let base = "http://desks.example:18782";
        let found = siblings(base, &listed(), &[base]);
        assert_eq!(
            found,
            [Place {
                name: "Korpi".into(),
                url: "http://desks.example:18778".into(),
                repo: String::new(),
            }]
        );
        // Every desk already configured by its url: nothing is added twice.
        let all = [base, "http://desks.example:18778/"];
        assert!(siblings(base, &listed(), &all).is_empty());
    }

    #[test]
    fn on_this_machine_a_desk_is_reached_at_its_own_port_and_shows_once() {
        let base = "http://localhost:8782";
        let found = siblings(base, &listed(), &[base]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "http://localhost:8778");
        // Configured by its outside url, the desk is still known here.
        let known = ["http://desks.example:18778", base];
        assert!(siblings(base, &listed(), &known).is_empty());
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    #[test]
    fn the_app_size_is_kept_and_read_back() {
        let dir = std::env::temp_dir().join(format!("desk-size-{}", std::process::id()));
        let path = dir.join("desk-size.json");
        assert_eq!(read_size(&path), Ok(None));
        write_size(&path, 115).unwrap();
        assert_eq!(read_size(&path), Ok(Some(115)));
        std::fs::write(&path, "{not json").unwrap();
        assert!(read_size(&path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A desk that is not running is away, which the app keeps quiet; one
    /// that answers wrongly is an error he sees.
    #[test]
    fn a_desk_that_does_not_answer_is_away_and_one_that_answers_wrongly_is_an_error() {
        use std::io::{Read, Write};
        let serve = |reply: &'static str| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(reply.as_bytes());
            });
            url
        };
        let read = |url: String| runtime().block_on(asks(url));
        // Accepted and closed without a word: nothing answered.
        assert!(matches!(read(serve("")), Err(Unread::Away(_))));
        let broken = "HTTP/1.1 500 Internal Server Error\r\ncontent-length: 4\r\nconnection: close\r\n\r\nboom";
        assert!(matches!(read(serve(broken)), Err(Unread::Wrong(_))));
        // A proxy in front of a desk that is not running (Tailscale serve
        // answers 502): away, not an error.
        let proxied = "HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        match read(serve(proxied)) {
            Err(Unread::Away(e)) => assert!(e.message.contains("not running"), "{e:?}"),
            other => panic!("a 502 reads as {other:?}"),
        }
        let garbled = "HTTP/1.1 200 OK\r\ncontent-length: 3\r\nconnection: close\r\n\r\n{x}";
        assert!(matches!(read(serve(garbled)), Err(Unread::Wrong(_))));
        let fine = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n[]";
        assert_eq!(read(serve(fine)).unwrap().len(), 0);
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    /// The Desk started with `words`, its main settings at `main`.
    fn open(words: &[&str], main: &std::path::Path, desks: Option<String>) -> (Profile, Loaded) {
        let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        let launch = Launch::read_in(&words, Some(main.to_path_buf()));
        let loaded = load_in(&launch, desks);
        (launch.profile, loaded)
    }

    /// The main Desk's settings in a folder of the test's own.
    fn main_in(name: &str, desks: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("desk-profile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("desk.json");
        std::fs::write(&main, format!(r#"{{"desks":[{desks}]}}"#)).unwrap();
        main
    }

    fn urls(places: &[Place]) -> Vec<&str> {
        places.iter().map(|p| p.url.as_str()).collect()
    }

    #[test]
    fn without_a_profile_the_desk_is_the_main_one_in_its_own_files() {
        let main = main_in("main", r#"{"url":"http://h:1"}"#);
        let (profile, loaded) = open(&[], &main, None);
        assert_eq!(profile, Profile::Main);
        let path = loaded.config.path().unwrap();
        assert_eq!(path, main);
        assert_eq!(drafts_path(path), main.with_file_name("desk-drafts.json"));
        assert_eq!(size_path(path), main.with_file_name("desk-size.json"));
        assert_eq!(title(&loaded.config, &profile), "Ahjo Desk");
        assert_eq!(profile.app_id(&APP), "ahjo-desk");
        assert_eq!(profile.app_identity(&APP), "io.ahjo.desk");
        assert_eq!(urls(&loaded.places), ["http://h:1"]);
        assert!(loaded.notice.is_none());
    }

    #[test]
    fn a_profile_keeps_its_settings_drafts_and_size_apart_and_names_its_window() {
        let main = main_in("named", r#"{"url":"http://h:1"}"#);
        let side = main.with_file_name("desk-profiles").join("side");
        std::fs::create_dir_all(&side).unwrap();
        std::fs::write(
            side.join("desk.json"),
            r#"{"desks":[{"url":"http://h:2"}],"title":"Side desk","icon":"side.ico"}"#,
        )
        .unwrap();
        let (profile, loaded) = open(&["--profile", "side"], &main, None);
        assert_eq!(profile, Profile::Named("side".into()));
        let path = loaded.config.path().unwrap().to_path_buf();
        assert_eq!(path, side.join("desk.json"));
        assert_eq!(urls(&loaded.places), ["http://h:2"], "only its own desk");
        assert_eq!(title(&loaded.config, &profile), "Side desk");
        assert_eq!(profile.app_id(&APP), "ahjo-desk-side");
        assert_eq!(profile.app_identity(&APP), "io.ahjo.desk.side");
        assert_eq!(
            icon_path(&loaded.config, &path),
            Some(side.join("side.ico"))
        );

        // Its drafts and size are written in its folder; the main Desk's
        // files beside desk.json are never touched.
        write_drafts(&drafts_path(&path), "{}").unwrap();
        write_size(&size_path(&path), 120).unwrap();
        assert!(side.join("desk-drafts.json").exists() && side.join("desk-size.json").exists());
        assert!(!main.with_file_name("desk-drafts.json").exists());
        assert!(!main.with_file_name("desk-size.json").exists());

        // Two profiles never share a file.
        let (other, loaded) = open(&["--profile", "other"], &main, None);
        let other_path = loaded.config.path().unwrap();
        assert_ne!(drafts_path(other_path), drafts_path(&path));
        assert_ne!(size_path(other_path), size_path(&path));
        assert_eq!(title(&loaded.config, &other), "Ahjo Desk · other");
        assert!(
            loaded.places.is_empty(),
            "a profile never written has no desks"
        );
    }

    #[test]
    fn the_desks_come_from_desk_then_a_profile_s_file_then_the_environment() {
        let main = main_in("order", r#"{"url":"http://h:1"}"#);
        let side = main.with_file_name("desk-profiles").join("side");
        std::fs::create_dir_all(&side).unwrap();
        std::fs::write(
            side.join("desk.json"),
            r#"{"desks":[{"url":"http://h:2"}]}"#,
        )
        .unwrap();
        let env = || Some("http://e:1,http://e:2".to_string());
        let main_desks = |a: &[&str], env: Option<String>| open(a, &main, env).1.places;
        // The main Desk: --desk, else the environment, else desk.json.
        assert_eq!(
            urls(&main_desks(&["--desk", "http://a:1"], env())),
            ["http://a:1"]
        );
        assert_eq!(urls(&main_desks(&[], env())), ["http://e:1", "http://e:2"]);
        assert_eq!(urls(&main_desks(&[], None)), ["http://h:1"]);
        // A profile: --desk, else its own file; never the environment's.
        let given = ["--desk", "http://a:1", "--profile", "side"];
        assert_eq!(urls(&main_desks(&given, env())), ["http://a:1"]);
        assert_eq!(
            urls(&main_desks(&["--profile", "side"], env())),
            ["http://h:2"]
        );
    }

    #[test]
    fn a_profile_s_pin_starts_the_profile_and_the_main_desk_s_the_program() {
        assert_eq!(Profile::Main.relaunch(), None);
        let command = Profile::Named("side".into()).relaunch().unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(command, format!("\"{}\" --profile side", exe.display()));
    }

    #[test]
    fn a_profile_that_names_none_keeps_nothing_and_says_so() {
        let main = main_in("refused", r#"{"url":"http://h:1"}"#);
        let bad: [&[&str]; 8] = [
            &["--desk", "--profle", "side"],
            &["--profile"],
            &["--profile", "Side"],
            &["--profile", "../x"],
            &["--profile", "nul"],
            &["--profle", "side"],
            &["--profile", "a", "--profile", "b"],
            &["side"],
        ];
        for bad in bad {
            let (profile, loaded) = open(bad, &main, Some("http://e:1".into()));
            assert_eq!(profile, Profile::Main, "{bad:?}");
            assert!(loaded.config.path().is_none(), "{bad:?} keeps nothing");
            assert!(
                loaded.places.is_empty(),
                "{bad:?} shows no desk of the main Desk's"
            );
            let notice = loaded.notice.expect("it says why");
            assert!(
                ["profile_unnamed", "argument_unread"].contains(&notice.code.as_str()),
                "{notice:?}"
            );
        }
    }
}

#[cfg(test)]
mod handover_tests {
    use super::*;

    /// A tmux server started anew gives a session the id of another, which has
    /// not heard what that one did (ahjo-5rhb).
    #[test]
    fn a_note_is_another_for_a_later_session_of_the_same_id() {
        let ask = ask("L1", "lamps-1", "lamp-maker", "2026-12-25T10:00:00Z");
        let to = |created| once(&ask, "$0", created, "Oak");
        assert_eq!(to(7), to(7));
        assert_ne!(to(7), to(8));
    }

    fn project(prefix: &str, path: &str) -> Project {
        Project {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            prefix: prefix.into(),
        }
    }

    fn ask(id: &str, bead: &str, session: &str, updated: &str) -> Ask {
        serde_json::from_value(serde_json::json!({
            "id": id, "bead": bead, "session": session, "updated_at": updated,
        }))
        .unwrap()
    }

    /// An ask from another store on this desk (AH93 is `ctx-rhn`) goes to
    /// that store's project, not the desk's.
    #[test]
    fn an_issue_finds_its_project_by_its_prefix() {
        let projects = [
            project("ahjo", "/srv/ahjo"),
            project("ctx", "/srv/context-citadel"),
            project("ctx-x", "/srv/longer"),
            project("", "/srv/none"),
        ];
        let of = |issue| project_of(issue, &projects).map(|p| p.path.as_str());
        assert_eq!(of("ctx-rhn"), Some("/srv/context-citadel"));
        assert_eq!(of("ahjo-ndec.13"), Some("/srv/ahjo"));
        assert_eq!(of("ctx-x-1"), Some("/srv/longer"));
        assert_eq!(of("ctxrhn"), None);
        assert_eq!(of("srv-1"), None);
        assert_eq!(of(""), None);
    }

    /// One session per project: a live session tied to the project's
    /// latest ask owns its answers; the gone one, a dead one and another
    /// project's do not.
    #[test]
    fn the_owner_is_the_live_session_on_the_project_s_latest_ask() {
        let asks = [
            ask("AH1", "ctx-a", "ctx-old", "2026-12-01"),
            ask("AH2", "ctx-b", "ctx-new", "2026-12-05"),
            ask("AH3", "ctx-c", "gone", "2026-12-09"),
            ask("AH4", "ctx-d", "dead", "2026-12-08"),
            ask("AH5", "ahjo-e", "ahjo-1", "2026-12-10"),
        ];
        let live: Vec<String> = ["ctx-old", "ctx-new", "ahjo-1"].map(String::from).into();
        assert_eq!(
            owner(&asks, "ctx", "gone", &live).as_deref(),
            Some("ctx-new")
        );
        assert_eq!(
            owner(&asks, "ctx", "gone", &live[..1]).as_deref(),
            Some("ctx-old")
        );
        assert_eq!(owner(&asks, "ctx", "gone", &[]), None);
        assert_eq!(owner(&asks, "srv", "gone", &live), None);
    }

    #[test]
    fn the_agent_is_the_one_set_else_the_launcher_s_first() {
        let launcher: Vec<String> = vec!["claude-code".into(), "codex".into()];
        assert_eq!(agent_for("", &launcher).as_deref(), Ok("claude-code"));
        assert_eq!(agent_for(" codex ", &launcher).as_deref(), Ok("codex"));
        assert!(agent_for("grok", &launcher).is_err());
        assert!(agent_for("", &[]).is_err());
        assert_eq!(agent_name("claude-code"), "Claude Code");
        assert_eq!(agent_name("codex"), "Codex");
        assert_eq!(agent_name("grok_build"), "Grok Build");
    }

    /// What Desk types into a session says it came from Ahjo Desk. A
    /// launch's brief has it as a line of its own; a running session's
    /// note is one line, so a line break never submits part of it.
    #[test]
    fn what_desk_types_starts_with_where_it_came_from() {
        let c = landmass();
        let a = ask("AH93", "ctx-rhn", "s", "x");
        let from = "[from Ahjo Desk · WisQi's answer to AH93 · ctx-rhn]";
        assert!(
            note(&c, &a).starts_with(&format!("{from} Desk: WisQi answered AH93")),
            "{}",
            note(&c, &a)
        );
        assert!(handover(&c, &a, "s").starts_with(&format!("{from}\n")));
        let n = handover_note(&c, &a, "s");
        assert!(
            !n.contains('\n') && n.starts_with(&format!("{from} Desk:")),
            "{n}"
        );
        let bare = ask("AH1", "", "s", "x");
        assert!(note(&c, &bare).starts_with("[from Ahjo Desk · WisQi's answer to AH1] "));
    }

    /// The fresh session hears his answer and the ask, and how to take it.
    #[test]
    fn a_handover_brief_carries_the_answer_and_how_to_take_the_ask() {
        let mut a = ask("AH93", "ctx-rhn", "brain-retrieval-quality", "2026-12-10");
        a.title = "Retrieval quality".into();
        a.answer = Some(
            serde_json::from_value(serde_json::json!({
                "verdict": "words", "comment": "Use the smaller index."
            }))
            .unwrap(),
        );
        let brief = handover(&landmass(), &a, &a.session);
        assert!(brief.contains("AH93 \"Retrieval quality\""), "{brief}");
        assert!(
            brief.contains("brain-retrieval-quality, is gone"),
            "{brief}"
        );
        assert!(
            brief.contains("The answer: Use the smaller index."),
            "{brief}"
        );
        assert!(
            brief.contains("`desk show AH93`") && brief.contains("`desk take AH93`"),
            "{brief}"
        );
    }

    /// Desk as Perttu has it on landmass and Windows (ahjo-lo6p.2).
    fn landmass() -> Config {
        Config {
            user: "WisQi".into(),
            desk_command: "desk".into(),
            ..Config::default()
        }
    }

    fn answered() -> Ask {
        let mut a = ask("AH93", "ctx-rhn", "brain-retrieval-quality", "2026-12-10");
        a.title = "Retrieval quality".into();
        a.answer = Some(
            serde_json::from_value(serde_json::json!({
                "verdict": "pick", "options": ["B"], "comment": "Use the smaller index."
            }))
            .unwrap(),
        );
        a
    }

    #[test]
    fn the_note_says_how_many_pins_came_with_the_answer() {
        let mut a = answered();
        let mark = |kind: &str| crate::model::Mark {
            kind: kind.into(),
            ..Default::default()
        };
        let mut says = |verdict: &str, comment: &str, kinds: &[&str]| {
            let answer = a.answer.as_mut().unwrap();
            (answer.verdict, answer.comment) = (verdict.into(), comment.into());
            a.marks = kinds.iter().map(|kind| mark(kind)).collect();
            let c = landmass();
            let (note, over) = (note(&c, &a), handover(&c, &a, "s"));
            let words = said(&a);
            assert!(note.contains(&format!("({words})")), "{note}");
            assert!(over.contains(&format!("({words})")), "{over}");
            words
        };
        assert_eq!(says("pick", "", &[]), "picked B");
        assert_eq!(says("pick", "", &["pin"]), "picked B + 1 pin");
        assert_eq!(says("pick", "", &["pin", "pin"]), "picked B + 2 pins");
        assert_eq!(says("accept", "", &["pin", "pen"]), "looks good + 2 marks");
        // Those on the document's words are not on the media.
        assert_eq!(says("pick", "", &["tick", "note"]), "picked B");
        assert_eq!(says("marks", "", &["pin", "tick"]), "marks only (1 pin)");
        assert_eq!(says("marks", "", &["tick"]), "marks only");
        assert_eq!(says("marks", "See", &["pin"]), "answered in words + 1 pin");
    }

    #[test]
    fn the_note_says_how_many_files_came_with_the_answer() {
        let mut a = answered();
        let mut says = |verdict: &str, marks: usize, names: &[Option<&str>]| {
            let answer = a.answer.as_mut().unwrap();
            (answer.verdict, answer.comment) = (verdict.into(), String::new());
            answer.attachments = (names.iter())
                .map(|name| crate::model::Attached {
                    name: name.map(str::to_owned),
                    ..Default::default()
                })
                .collect();
            let pin = crate::model::Mark {
                kind: "pin".into(),
                ..Default::default()
            };
            a.marks = vec![pin; marks];
            let (c, words) = (landmass(), said(&a));
            assert!(note(&c, &a).contains(&format!("({words})")));
            words
        };
        let file = Some("notes.txt");
        assert_eq!(says("marks", 1, &[file]), "marks only (1 pin), with 1 file");
        assert_eq!(says("pick", 0, &[None]), "picked B, with 1 picture");
        assert_eq!(
            says("pick", 2, &[None, None]),
            "picked B + 2 pins, with 2 pictures"
        );
        assert_eq!(says("accept", 0, &[None, file]), "looks good, with 2 files");
        assert_eq!(says("marks", 0, &[file]), "with 1 file");
    }

    /// With no name or command set, what Desk types into a session names
    /// neither this machine's user nor its desk command (ahjo-lo6p.2).
    #[test]
    fn what_desk_types_names_no_one_by_default() {
        let c = Config::default();
        let a = answered();
        for words in [
            from_line(&c, &a),
            note(&c, &a),
            handover(&c, &a, "s"),
            handover_note(&c, &a, "s"),
        ] {
            for word in ["/home/", "WisQi", "desk show", "desk take"] {
                assert!(!words.contains(word), "{word} in {words}");
            }
            assert!(words.contains("the user's answer to AH93"), "{words}");
        }
        assert_eq!(
            note(&c, &a),
            format!(
                "[from Ahjo Desk · the user's answer to AH93 · ctx-rhn] Desk: the user answered AH93 ({}).",
                said(&a)
            )
        );
        assert!(!c.is_his("WisQi") && !c.is_his(""));
    }

    /// The user's name and the command come from the settings (ahjo-lo6p.2);
    /// no word says who the user is beyond that.
    #[test]
    fn what_desk_types_takes_the_name_and_the_command_from_the_settings() {
        let c = landmass();
        let a = answered();
        let said = said(&a);
        assert_eq!(
            note(&c, &a),
            format!(
                "[from Ahjo Desk · WisQi's answer to AH93 · ctx-rhn] Desk: WisQi answered AH93 ({said}). Read it with: desk show AH93"
            )
        );
        assert_eq!(
            handover(&c, &a, "s"),
            format!(
                "[from Ahjo Desk · WisQi's answer to AH93 · ctx-rhn]\nDesk: WisQi answered AH93 \"Retrieval quality\" ({said}). The session that asked it, s, is gone, so the ask is yours now.\n\nThe answer: Use the smaller index.\n\nRead the ask and the whole answer with `desk show AH93`, run `desk take AH93` here so the desk ties it to this session, then carry on with the work it was for."
            )
        );
        assert!(c.is_his("WisQi") && !c.is_his("ahjo-lead"));
    }
}
