//! What the app remembers on this device: the node it talks to, whether
//! keys are on, the fleet as last seen, and each page's own section, by
//! page id. One JSON file in the config folder (`%APPDATA%\Ahjo\app.json`,
//! `$XDG_CONFIG_HOME/ahjo/app.json`), or the file `AHJO_SWARM_CONFIG` names.
//! A file that doesn't read is reported and set aside, never silently
//! replaced; what it holds that this app does not know is kept as it reads.
//! The running app keeps it as a [`crate::settings_file::SettingsFile`]: an
//! edit made outside it applies at once (`Hub::watch`).

use crate::link::fleet::Dial;
use ahjo_core::Error;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The node of the app's own environment, on its default port: a Windows
/// node listens on 7301 so it can sit beside a WSL node on 7300.
#[cfg(not(windows))]
pub const DEFAULT_NODE: &str = "http://127.0.0.1:7300";
#[cfg(windows)]
pub const DEFAULT_NODE: &str = "http://127.0.0.1:7301";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
pub struct Settings {
    pub node: String,
    /// The other nodes the app shows beside `node`, each by its address.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<String>,
    /// The nodes switched off, by address: the app does not connect to them,
    /// so nothing of theirs shows. Their work runs on.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub off: BTreeSet<String>,
    /// Keys on: chords are intercepted.
    pub keys: bool,
    /// A shortcut's keys show at the foot of the window as it runs: for
    /// showing someone the app, so off unless turned on.
    pub show_keys: bool,
    /// The theme's direction, by its key (`theme::Direction::key`).
    pub theme: String,
    /// The whole app's size, in percent (`zoom::app`).
    pub size: u16,
    /// The side panel (the sessions, on every page) is open; put
    /// away it is a narrow edge.
    pub side_open: bool,
    /// The side panel's width while open, as last dragged.
    pub side_width: f32,
    /// The edge of the window the panel stands at: `right` or `left`.
    pub panel_edge: String,
    /// The panel's width, as last dragged.
    pub panel_width: f32,
    /// The panel's width while its content stands in columns
    /// ([`crate::panel::Panel::wide`]), as last dragged.
    pub wide_panel_width: f32,
    /// The heights of what is there for one act under the panel's tabs
    /// ([`crate::panel::Panel::passing`]), once dragged, by its name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub passing_heights: BTreeMap<String, f32>,
    /// The widths of the pages' columns that were dragged, by the column's
    /// name ([`crate::column::Column`]).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub columns: BTreeMap<String, f32>,
    /// The nodes as last seen, by id: what each is called, so one that is
    /// away keeps its name until it answers again, across restarts too.
    pub nodes: BTreeMap<String, KnownNode>,
    /// The user's panels as they left them; none kept is one, empty.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::kept_panels::read"
    )]
    pub panels: Option<crate::kept_panels::KeptPanels>,
    /// The nodes' connections to other products the user knows of, each
    /// `<node> <product>/<instance>`: a connection is said once.
    pub told: BTreeSet<String>,
    /// Each page's section, by its id, and whatever else the file holds.
    #[serde(flatten)]
    pub sections: Map<String, Value>,
}

/// A node as the app last saw it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KnownNode {
    /// The user's own name for it, shown in place of what it reports.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub device: String,
    pub environment: String,
    /// When its link last went, Unix ms: an away device says since when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<u64>,
    /// The address in these settings it last answered at.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    /// What a page remembers of it, kept as it reads.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Serialize for Settings {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Settings::serialize(self, s)
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut file = Map::<String, Value>::deserialize(d)?;
        upgrade(&mut file);
        Settings::deserialize(Value::Object(file)).map_err(serde::de::Error::custom)
    }
}

/// Brings a file an older app wrote up to this one's words: the fleet it
/// kept as `places` is `nodes`. Should both be there (an older app wrote
/// beside a newer one), `nodes` is the newer and stands.
fn upgrade(file: &mut Map<String, Value>) {
    if let Some(places) = file.remove("places") {
        file.entry("nodes").or_insert(places);
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            node: DEFAULT_NODE.into(),
            others: vec![],
            off: Default::default(),
            keys: true,
            show_keys: false,
            theme: crate::theme::Direction::default().key().into(),
            size: crate::zoom::app::DEFAULT,
            side_open: true,
            side_width: crate::theme::size::SIDE,
            panel_edge: "right".into(),
            panel_width: crate::theme::size::PANEL,
            wide_panel_width: crate::theme::size::PANEL_WIDE,
            passing_heights: BTreeMap::new(),
            columns: Default::default(),
            nodes: Default::default(),
            told: Default::default(),
            panels: None,
            sections: Map::new(),
        }
    }
}

/// What a remembered node is called: the name the user gave it, or else its
/// device's, with its environment where the device has another node, and the
/// start of its id where even that is the same.
pub fn label(nodes: &BTreeMap<String, KnownNode>, node: &str) -> String {
    let Some(known) = nodes.get(node) else {
        return String::new();
    };
    if !known.name.is_empty() {
        return known.name.clone();
    }
    let on_device = || nodes.values().filter(|n| n.device == known.device);
    if on_device().count() < 2 {
        return known.device.clone();
    }
    let label = format!("{} {}", known.device, known.environment);
    if on_device()
        .filter(|n| n.environment == known.environment)
        .count()
        < 2
    {
        return label;
    }
    let start: String = node.chars().take(4).collect();
    format!("{label} {start}")
}

impl Settings {
    /// Every node's address, in the order they show.
    pub fn addresses(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.node).chain(&self.others)
    }

    /// Puts `to` where the address `from` is: its switch and its node's
    /// name stay.
    pub fn readdress(&mut self, from: &str, to: &str) {
        for address in std::iter::once(&mut self.node).chain(&mut self.others) {
            if address == from {
                *address = to.to_owned();
            }
        }
        if self.off.remove(from) {
            self.off.insert(to.to_owned());
        }
        for known in self.nodes.values_mut().filter(|k| k.address == from) {
            known.address = to.to_owned();
        }
    }

    /// Switches the first node on when no other is, as the app follows it
    /// then.
    pub fn keep_one_on(&mut self) {
        if self.addresses().all(|a| self.off.contains(a)) {
            self.off.remove(&self.node);
        }
    }

    /// The nodes to follow: every one that is switched on. The app always
    /// follows one, so with all of them off it is the first.
    pub fn dials(&self) -> Vec<Dial> {
        let dial = |address: &String| Dial {
            address: address.clone(),
            node: (self.nodes.iter())
                .find(|(_, known)| known.address == *address)
                .map(|(id, _)| id.clone()),
        };
        let on: Vec<Dial> = (self.addresses())
            .filter(|a| !self.off.contains(*a))
            .map(dial)
            .collect();
        if on.is_empty() {
            return vec![dial(&self.node)];
        }
        on
    }
}

/// `size` under `name` among `sizes`, or none of it.
pub fn keep_by_name(sizes: &mut BTreeMap<String, f32>, name: &str, size: Option<f32>) {
    match size {
        Some(size) => drop(sizes.insert(name.to_owned(), size)),
        None => drop(sizes.remove(name)),
    }
}

/// A panel width as kept: between the least and the most a panel takes.
pub fn panel_width(width: f32) -> f32 {
    use crate::theme::size;
    if !width.is_finite() {
        return size::PANEL;
    }
    width.clamp(size::PANEL_MIN, size::PANEL_MAX)
}

/// A side panel width as kept: between the least and the most it takes.
pub fn side_width(width: f32) -> f32 {
    use crate::theme::size;
    if !width.is_finite() {
        return size::SIDE;
    }
    width.clamp(size::SIDE_MIN, size::SIDE_MAX)
}

pub fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AHJO_SWARM_CONFIG") {
        return Some(p.into());
    }
    let dir = if cfg!(windows) {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Ahjo"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|d| d.join("ahjo"))
    }?;
    Some(dir.join("app.json"))
}

/// The settings Ahjo Swarm keeps on this device, as they read now: for
/// an app of the kit that runs on its own (Desk, Brain) and follows
/// Swarm's node, theme or size. None when there are none or they do not
/// read; the file is only read.
pub fn swarm() -> Option<Settings> {
    Settings::parse(&std::fs::read_to_string(path()?).ok()?)
}

/// The panel's first width before it opened wide enough to read a file.
const OLD_PANEL: f32 = 300.;

impl Settings {
    pub fn parse(text: &str) -> Option<Self> {
        let mut settings: Self = serde_json::from_str(text).ok()?;
        // Every save wrote the panel's first width, so a file that holds the
        // old one (300) was never dragged: it takes the new first width.
        if settings.panel_width == OLD_PANEL {
            settings.panel_width = crate::theme::size::PANEL;
        }
        settings.side_width = side_width(settings.side_width);
        settings.wide_panel_width = panel_width(settings.wide_panel_width);
        Some(settings)
    }

    /// Page `id`'s section: its defaults while it has none.
    pub fn section<T: DeserializeOwned + Default>(&self, id: &str) -> Result<T, Error> {
        match self.sections.get(id) {
            None => Ok(T::default()),
            Some(v) => T::deserialize(v).map_err(|e| {
                Error::new(
                    "settings_unreadable",
                    format!("{id}'s settings do not read: {e}"),
                )
            }),
        }
    }

    /// Writes page `id`'s section.
    pub fn set_section<T: Serialize>(&mut self, id: &str, value: &T) -> Result<(), Error> {
        let v = serde_json::to_value(value).map_err(|e| {
            Error::new(
                "settings_unwritable",
                format!("{id}'s settings do not write: {e}"),
            )
        })?;
        self.sections.insert(id.to_string(), v);
        Ok(())
    }

    /// What page `id`'s section keeps under `key`.
    pub fn value(&self, id: &str, key: &str) -> Option<&Value> {
        self.sections.get(id)?.get(key)
    }

    /// Keeps `value` under `key` in page `id`'s section, leaving the rest
    /// of it as it is.
    pub fn set_value(&mut self, id: &str, key: &str, value: Value) {
        let section = self
            .sections
            .entry(id.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !section.is_object() {
            *section = Value::Object(Map::new());
        }
        if let Value::Object(section) = section {
            section.insert(key.to_string(), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_that_do_not_read_leave_the_rest_standing() {
        let text = r#"{"size": 120, "panels": {"all": 3}}"#;
        let read = Settings::parse(text).unwrap();
        assert_eq!((read.size, read.panels), (120, None));
    }

    #[test]
    fn a_node_keeps_its_name_and_switch_at_a_new_address() {
        let mut s = Settings {
            node: "one".into(),
            others: vec!["two".into()],
            ..Default::default()
        };
        s.off.insert("two".into());
        let known = KnownNode {
            name: "workshop".into(),
            address: "two".into(),
            ..Default::default()
        };
        s.nodes.insert("n".into(), known);
        s.readdress("two", "three");
        assert_eq!(s.others, ["three"]);
        assert_eq!(s.nodes["n"].address, "three");
        assert!(s.off.contains("three") && !s.off.contains("two"));

        // The app follows one always, and the settings say so.
        s.off.insert("one".into());
        s.keep_one_on();
        assert!(!s.off.contains("one"));
    }

    #[test]
    fn settings_round_trip_keeping_what_they_do_not_know() {
        let mut s = Settings {
            keys: false,
            ..Default::default()
        };
        s.nodes.insert(
            "n".into(),
            KnownNode {
                device: "rig".into(),
                environment: "wsl".into(),
                name: "workshop".into(),
                ..Default::default()
            },
        );
        s.set_section("toy", &vec![1, 2]).unwrap();
        let back = Settings::parse(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.section::<Vec<u8>>("toy").unwrap(), [1, 2]);
        assert_eq!(back.section::<Vec<u8>>("other").unwrap(), Vec::<u8>::new());
        assert_eq!(
            back.section::<String>("toy").unwrap_err().code,
            "settings_unreadable"
        );
        // A kept width wins; the old first width was never a choice.
        let kept = |w: f32| Settings::parse(&format!(r#"{{"panel_width":{w}}}"#)).unwrap();
        assert_eq!(kept(300.).panel_width, crate::theme::size::PANEL);
        assert_eq!(kept(640.).panel_width, 640.);
        assert_eq!(
            Settings::parse("{}").unwrap().panel_width,
            crate::theme::size::PANEL
        );
        // What an older app wrote, and a page not built here, stays.
        let old = r#"{"node":"http://rig:7300","font_size":16,"places":{"n":{"device":"rig","environment":"wsl","sessions":[{"name":"a"}]}}}"#;
        let s = Settings::parse(old).unwrap();
        assert!(s.keys, "keys default on");
        let again: Value = serde_json::to_value(&s).unwrap();
        assert_eq!(again["font_size"], 16);
        assert_eq!(again["nodes"]["n"]["sessions"][0]["name"], "a");
        assert!(Settings::parse("[1]").is_none());
    }

    #[test]
    fn every_node_switched_on_is_followed_under_the_id_it_last_had() {
        let mut s = Settings {
            node: "http://a:1".into(),
            others: vec!["http://b:2".into(), "http://c:3".into()],
            ..Default::default()
        };
        s.nodes.insert(
            "bee".into(),
            KnownNode {
                address: "http://b:2".into(),
                ..Default::default()
            },
        );
        s.off.insert("http://c:3".into());
        let dial = |address: &str, node: Option<&str>| Dial {
            address: address.into(),
            node: node.map(str::to_string),
        };
        assert_eq!(
            s.dials(),
            [dial("http://a:1", None), dial("http://b:2", Some("bee"))]
        );
        s.off.insert("http://a:1".into());
        assert_eq!(s.dials(), [dial("http://b:2", Some("bee"))]);
        s.off.insert("http://b:2".into());
        assert_eq!(s.dials(), [dial("http://a:1", None)], "one always is");
        let back = Settings::parse(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn an_old_file_loads_with_its_nodes() {
        // An app before the word was nodes kept the fleet as places.
        let old = r#"{"places":{"rig-wsl":{"device":"rig","environment":"wsl","address":"100.64.0.1:7300","seen":5}}}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        let node = &s.nodes["rig-wsl"];
        assert_eq!(
            (node.device.as_str(), node.environment.as_str()),
            ("rig", "wsl")
        );
        assert_eq!(
            (node.address.as_str(), node.seen),
            ("100.64.0.1:7300", Some(5))
        );
        assert!(!s.sections.contains_key("places"), "{:?}", s.sections);
        let again = serde_json::to_value(&s).unwrap();
        assert!(again.get("places").is_none(), "saved under the new word");
        assert_eq!(again["nodes"]["rig-wsl"]["device"], "rig");
        // Both, as an older app writing beside a newer one leaves them:
        // the newer word's fleet stands, and the file still reads.
        let both = r#"{"nodes":{"a":{"device":"new","environment":"wsl"}},"places":{"b":{"device":"old","environment":"wsl"}}}"#;
        let s = Settings::parse(both).unwrap();
        assert_eq!(s.nodes.keys().collect::<Vec<_>>(), ["a"]);
    }
}
