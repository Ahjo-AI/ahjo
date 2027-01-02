//! The desks this app answers for, and what it keeps of its own. A desk is
//! on Ahjo Desk's server ([`ahjo`]), at a path of its address. The server
//! validates every answer, keeps it, and passes it on to Beads and the
//! brain, so the app does none of that.

mod ahjo;

use ahjo::At;
pub use ahjo::{attached_name, forget, keep, kept};

use crate::model::{Answer, Ask};
use ahjo_app_kit::Error;
use ahjo_app_kit::connection::{ConnectionEdit, ConnectionListed};
use ahjo_app_kit::link::http;
pub use ahjo_app_kit::link::server::{OLDER, off, runtime};
use ahjo_app_kit::link::server::{Product, is_away};
use ahjo_app_kit::profile::{App, Profile};
use ahjo_app_kit::settings_file::{self, SettingsFile};
use ahjo_desk_contract::StoredRef;
pub use ahjo_desk_contract::Untold;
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
    /// Have the desk tell the asking agent's session when an answer is sent.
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
    /// How tall the stored answers' group stands at most before it scrolls,
    /// as he dragged its top edge; none, a share of the list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stored_h: Option<f32>,
    /// The node that reaches the sessions; empty, the one Ahjo Swarm
    /// talks to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub node: String,
    /// The desks he turned on or off, by their address. One not named here
    /// is shown unless its project is paused or retired in the register.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub shown: std::collections::BTreeMap<String, bool>,
    /// The connections he has been told of, each said once
    /// (`connections`).
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub told: std::collections::BTreeSet<String>,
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
    /// desk server writes on a comment he sends. Empty, no comment is taken
    /// for his.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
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
            stored_h: None,
            node: String::new(),
            shown: Default::default(),
            told: Default::default(),
            title: String::new(),
            icon: String::new(),
            user: String::new(),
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

    /// Whether `author` is his name on the desks.
    pub fn is_his(&self, author: &str) -> bool {
        let user = self.user.trim();
        !user.is_empty() && author == user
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

/// The projects paused or retired in the register, by their [`folder`], each
/// with that word.
pub type Statuses = BTreeMap<String, String>;

/// A project's folder as [`Statuses`] has it.
pub fn folder(path: &str) -> &str {
    path.trim_end_matches('/')
}

/// What the node last said of them, beside `desk.json` at `config`: the desks
/// to leave off before it answers.
pub fn statuses_path(config: &std::path::Path) -> PathBuf {
    config.with_file_name("desk-statuses.json")
}

/// The statuses kept at `path`; none when there are none to read, as the node
/// says them again.
pub fn read_statuses(path: &std::path::Path) -> Statuses {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Statuses::new();
    };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        log::warn!("{} does not read: {e}", path.display());
        Statuses::new()
    })
}

/// Keeps `statuses` at `path`, whole.
pub fn write_statuses(path: &std::path::Path, statuses: &Statuses) -> Result<(), Error> {
    let fail = |e| file_error("file_unwritable", path, e);
    settings_file::write(path, &json(statuses)).map_err(fail)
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

/// A desk as its server lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listed {
    pub name: String,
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

/// The listed desks that are not among the `known` addresses.
pub fn siblings(listed: &[Listed], known: &[&str]) -> Vec<Place> {
    let is_new = |desk: &&Listed| !known.iter().any(|it| same_place(it, &desk.url));
    let place = |desk: &Listed| Place {
        name: desk.name.clone(),
        url: desk.url.clone(),
        repo: desk.repo.clone(),
    };
    listed.iter().filter(is_new).map(place).collect()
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

/// A session on the node.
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
}

impl Live {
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
        sessions: (sessions.into_iter())
            .filter(|s| !is_away(s) && !is_unread(s))
            .filter_map(running)
            .collect(),
    })
}

/// The projects paused or retired on the node at `node`.
pub async fn statuses(node: String) -> Result<Statuses, Error> {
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
            Some((folder(p["path"].as_str()?).to_owned(), status.to_owned()))
        })
        .collect())
}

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

fn at(base: &str) -> Result<At<'_>, Error> {
    let what = || Error::new("not_a_desk", format!("{base} names no desk"));
    At::of(base).ok_or_else(what)
}

/// Every ask of the desk at `base`.
pub async fn asks(base: String) -> Result<Vec<Ask>, Unread> {
    match At::of(&base) {
        Some(at) => at.asks().await,
        None => Err(Unread::Many(ahjo::desks(&base).await?)),
    }
}

/// The desks beside the one at `base`, as its server lists them.
pub async fn desks(base: String) -> Result<Vec<Listed>, Error> {
    ahjo::desks(At::of(&base).map_or(&*base, |at| at.server)).await
}

/// The server a desk's address is on; none when it names no desk of one.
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
    at(&base)?.world().await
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
    at(&base)?.done(id, round, words, to_tell).await
}

/// Sends a file to go with an answer; one without a name is a picture.
pub async fn attach(
    base: String,
    bytes: Vec<u8>,
    name: Option<String>,
) -> Result<crate::model::Attached, Error> {
    at(&base)?.attach(bytes, name).await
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
    let at = at(&base)?;
    at.answer(id, payload, seen, marks, to_tell).await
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
    at(&base)?.store_answer(id, payload, marks, seen).await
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

/// Has the desk tell the session `to` of the stored answers `asked` as his
/// thinking, in one message. They stay stored.
pub async fn discuss(asked: Vec<Shown>, to: Running, note: String) -> Result<(), Error> {
    let mut all = by_server(&asked).into_iter();
    let (Some((server, asks)), None) = (all.next(), all.next()) else {
        let why = "one session can discuss only the answers of one Desk server at a time";
        return Err(Error::new("two_servers", why));
    };
    ahjo::discuss(&server, asks, to, note).await
}

/// The desk's code for a session that was not told, or may not have been.
pub const NOT_TOLD: &str = "not_told";

/// His answers on the desk at `base` whose sessions were not told.
pub async fn untold(base: String) -> Result<Vec<Untold>, Error> {
    at(&base)?.untold().await
}

/// He needs nobody told his answer to `id`, which did not arrive as `line`.
pub async fn drop_untold(base: String, id: String, line: i64) -> Result<(), Error> {
    at(&base)?.drop_untold(id, line).await
}

/// Has the desk tell the session `to` of his answer to `id`.
pub async fn tell(base: String, id: String, to: Running) -> Result<(), Error> {
    at(&base)?.tell(id, to).await
}

/// Drops an open ask: it leaves his list, with `comment` when he wrote
/// one. No session is told of it. A round posted since is not dropped.
pub async fn drop_ask(base: String, id: String, round: u32, comment: String) -> Result<Ask, Error> {
    let comment = comment.trim().to_owned();
    at(&base)?.drop_ask(id, round, comment).await
}

/// Follows a desk while `live` holds `generation`: `changed` is called at
/// each change it reports, and when it stops or starts answering.
pub async fn follow(
    base: String,
    live: Arc<AtomicU64>,
    generation: u64,
    changed: impl Fn() + Send + 'static,
) {
    let Some(at) = At::of(&base) else {
        return;
    };
    let mut answers = true;
    while live.load(Ordering::Relaxed) == generation {
        let mut seen = at.last_read();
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
    At::of(base).map_or_else(String::new, |at| at.media_url(ask, round, media, small))
}

/// Where a file attached to an answer is.
pub fn attachment_url(base: &str, id: &str) -> String {
    At::of(base).map_or_else(String::new, |at| at.attachment_url(id))
}

/// Where the desk has its world's painting for `place`, as the desk names
/// it, or the clip of its stage.
pub fn painting_url(base: &str, place: &str) -> String {
    At::of(base).map_or_else(String::new, |at| at.painting_url(place))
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
        assert!(same_place(
            "http://localhost:8778/",
            "http://127.0.0.1:8778"
        ));
    }
}

#[cfg(test)]
mod sibling_tests {
    use super::*;

    #[test]
    fn a_listed_desk_he_has_already_shows_once() {
        let desk = |name: &str, key: &str| Listed {
            name: name.into(),
            url: format!("http://127.0.0.1:7325/{key}"),
            repo: String::new(),
        };
        let listed = [desk("Ahjo", "ahjo"), desk("Korpi", "korpi")];
        let found = siblings(&listed, &["http://localhost:7325/ahjo/"]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "http://127.0.0.1:7325/korpi");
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
        let other = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        assert!(matches!(read(serve(other)), Err(Unread::Wrong(_))));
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
