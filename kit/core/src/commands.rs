//! Requests and responses for the commands every node serves.

use std::{collections::BTreeMap, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Show the config file's path and the keys and values this node loaded.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigShow {
    /// Only this section. The file has [node] and a section for each area.
    pub section: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ConfigShown {
    pub path: PathBuf,
    pub sections: BTreeMap<String, Map<String, Value>>,
}

/// Show which page each connected Ahjo Swarm app is on.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewShow {}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ViewsShown {
    pub apps: Vec<AppView>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AppView {
    pub app: u64,
    #[serde(flatten)]
    pub view: View,
}

/// Open a page in Swarm and optionally reveal one thing on it.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewOpen {
    /// sessions, files, harness, agents, issue, relays, scheduled, processes, host or settings;
    /// plugins, with plugin, shows a plugin beside the page shown.
    pub page: String,
    /// A file path to reveal.
    pub path: Option<String>,
    /// An issue to reveal.
    pub item: Option<String>,
    /// A relay run to reveal.
    pub run: Option<String>,
    /// A relay to reveal.
    pub relay: Option<String>,
    /// A session to reveal.
    pub session: Option<String>,
    /// A setting to reveal.
    pub setting: Option<String>,
    /// A service to reveal, on processes.
    pub service: Option<String>,
    /// An agent ID on Agents, or a folder on Harness.
    pub agent: Option<String>,
    /// A plugin to show in the panel, on page plugins (plugin list names them).
    pub plugin: Option<String>,
    /// A run's step, or the harness for an agent.
    pub step: Option<String>,
}

/// Open Swarm's Send to Session with text for the user to send.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewSend {
    /// What to send, such as brain page knowledge/x/y.md.
    pub text: String,
}

/// List Ahjo's versions this node's build reaches, newest first, each with
/// the notes on what moved for the user; and which one the node runs.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VersionList {}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct VersionsListed {
    /// The node's build, `0.0.1+8cdb58b`.
    pub build: String,
    /// The version the node runs, when its build is one.
    pub current: Option<u32>,
    pub versions: Vec<crate::versions::Version>,
}

crate::typed_commands! {
    names NAMES;
    ConfigShow => "config_show", ConfigShown;
    ViewShow => "view_show", ViewsShown;
    ViewOpen => "view_open", View;
    ViewSend => "view_send", View;
    VersionList => "version_list", VersionsListed;
}

/// The page an app shows, reported over its socket and returned by view commands.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct View {
    pub page: Option<String>,
}
