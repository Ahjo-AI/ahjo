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

/// List the areas of this node, such as brain or media, and whether each is
/// ready, not set up yet (which keys its config lacks, and what they give),
/// disabled, or closed because its stored data could not be opened (and why).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AreaList {}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AreasListed {
    pub areas: Vec<AreaListed>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct AreaListed {
    pub name: String,
    pub state: AreaState,
    /// The settings an unconfigured area lacks; what does not need them works.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unset: Vec<Unset>,
    /// Why a closed area is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AreaState {
    Ready,
    Unconfigured,
    Off,
    /// What the node stored for it could not be opened as the node started.
    Closed,
}

/// A setting left out of the node's config that something needs.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct Unset {
    /// As the config names it: `[host] records`.
    pub setting: String,
    /// What works once it is set.
    pub gives: String,
}

impl Unset {
    pub fn new(setting: &str, gives: &str) -> Unset {
        Unset {
            setting: setting.to_owned(),
            gives: gives.to_owned(),
        }
    }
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
    /// A session to reveal: in Peek, unless a window shows it.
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

/// Open Swarm's Send to Session with text for the user to send. An agent's
/// waits in a hidden panel until the user opens it, or closes the app.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewSend {
    /// What to send, such as brain page knowledge/x/y.md.
    pub text: String,
}

/// List the settings of each connected Ahjo Swarm app (its theme, zoom,
/// shortcuts and what each page keeps): each with its value now and what it
/// takes. config show has the node's own configuration.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingList {
    /// Only this app, by its number in view show.
    pub app: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SettingsListed {
    pub apps: Vec<AppSettings>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AppSettings {
    pub app: u64,
    pub settings: Vec<SettingShown>,
    /// Why this app gave none, as one of an older build does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A setting of an Ahjo Swarm app.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct SettingShown {
    /// Its name, whose it is first: app.theme.
    pub setting: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub value: Value,
    /// The values it takes, when it takes only some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
}

/// Change a setting of an open Ahjo Swarm app, such as app.theme, as its
/// Settings page does; it applies at once. app.node, the node the app talks
/// to, changes on that page only.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingEdit {
    /// The setting, as setting list names it.
    pub setting: String,
    /// Its new value: on or off, a number, one of its choices, text, or a
    /// table's rows as JSON.
    pub value: String,
    /// The app to change, by its number in view show; needed when several
    /// are connected.
    pub app: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SettingEdited {
    pub app: u64,
    #[serde(flatten)]
    pub setting: SettingShown,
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
    AreaList => "area_list", AreasListed;
    ViewShow => "view_show", ViewsShown;
    ViewOpen => "view_open", View;
    ViewSend => "view_send", View;
    SettingList => "setting_list", SettingsListed;
    SettingEdit => "setting_edit", SettingEdited;
    VersionList => "version_list", VersionsListed;
}

/// The page an app shows, reported over its socket and returned by view commands.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct View {
    pub page: Option<String>,
}
