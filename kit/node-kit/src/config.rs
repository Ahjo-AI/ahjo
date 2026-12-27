//! The node's config file, `config.toml` in its config dir: `[node]` for
//! the node itself and one section per area, which the area reads as its
//! own type ([`Config::section`]). `enabled = false` in an area's section
//! keeps the area from being built. An unknown section, an unknown key or a
//! value of the wrong kind stops the node, so a typo can't quietly drop a
//! setting. A relative path is read from the file's folder, and `~` is the
//! home folder ([`Config::path`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ahjo_core::{Error, commands::ConfigShown};
use serde::Deserialize;
use serde::de::DeserializeOwned;

pub const FILE: &str = "config.toml";

/// The section the node itself reads.
pub const NODE: &str = "node";

const ENABLED: &str = "enabled";

#[derive(Clone, Debug)]
pub struct Config {
    /// The section that is not an area's: [`NODE`], or a product's
    /// [`crate::product::SECTION`].
    own: &'static str,
    table: toml::Table,
    /// The file, in whose folder relative paths are.
    file: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NodeSection {
    /// `addr:port`; the environment's port on loopback if absent.
    pub listen: Option<String>,
    /// The device's name; the hostname if absent.
    pub device: Option<String>,
    /// More host names requests may be addressed to.
    pub names: Vec<String>,
    /// Each environment's port: `windows = 7310`.
    pub ports: BTreeMap<String, u16>,
    /// The folder of the apps this node hands out (`serve::apps`), where
    /// `ahjo install` and `ahjo upgrade` put them; `ahjo/apps` in the
    /// user's data folder if absent (`serve::apps::in_data_home`).
    pub apps: Option<PathBuf>,
    /// The decision desk the apps it hands out open on, as another machine
    /// reaches it: `http://rig.tail1.ts.net:18782`.
    pub desk: Option<String>,
    /// The door the remote connectors' tunnels reach, serving only the tool
    /// sets: `{ listen = "127.0.0.1:7320", on_new_client = "..." }`.
    pub connectors: Option<Connectors>,
    /// Additional sets served only through the connectors’ door.
    pub connector_sets: Vec<ConnectorSet>,
    /// Optional private file containing more `[[connector_sets]]` tables.
    pub connector_sets_file: Option<PathBuf>,
    /// The file the tool sets tell a chat to read before it writes a
    /// session's brief: `~/skills/swarm-brief/SKILL.md`. None, they name
    /// no file.
    pub brief: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectorSetsFile {
    connector_sets: Vec<ConnectorSet>,
}

/// A private connector assembled from settings on this node.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorSet {
    pub name: String,
    pub instructions: PathBuf,
    pub forward: Option<String>,
    pub forward_token_file: Option<PathBuf>,
    pub desk: Option<String>,
    /// A compiled set (`muse`, `assistant`) whose tools, `swarm_*` reach and
    /// call marks this set takes whole, in place of `tools`. Its own
    /// instructions, forward and file roots still apply, and it leaves what
    /// the base leaves, so a base that forwards the brain reaches no brain.
    pub base: Option<String>,
    #[serde(default)]
    pub files: ConnectorFiles,
    #[serde(default)]
    pub tools: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConnectorFiles {
    pub roots: Vec<PathBuf>,
    pub withheld: Vec<PathBuf>,
}

/// `[node] connectors`: a second address that serves only `/mcp/<set>`, so
/// a call through a tunnel is told from one through the node's own door.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connectors {
    /// `addr:port`, on loopback: what the tunnels reach. Every call through
    /// it, but a configured set's, is recorded in the node's dir.
    pub listen: String,
    /// Run once for each client never seen before, beside its first message,
    /// with one JSON object on stdin: `{kind: "new_client", set, client,
    /// user, at, calls}`, where `client` is the product its User-Agent names,
    /// `user` the Cloudflare Access user or null, and `calls` the path of the
    /// record of calls. It has two minutes, and what it leaves running ends
    /// with it. One that fails is said in the node's log and not run again.
    pub on_new_client: Option<PathBuf>,
}

impl NodeSection {
    /// Where the node listens unless told otherwise: `listen`, or else
    /// `environment`'s port (from `ports`) on loopback.
    pub fn address(&self, environment: crate::identity::Environment) -> Result<String, Error> {
        if let Some(listen) = &self.listen {
            return Ok(listen.clone());
        }
        let mut ports = crate::identity::Ports::default();
        for (environment, port) in &self.ports {
            ports
                .set(&format!("{environment}={port}"))
                .map_err(|e| refused(format!("node.ports: {e:#}")))?;
        }
        Ok(format!("127.0.0.1:{}", ports.of(environment)))
    }
}

fn refused(message: String) -> Error {
    Error::new("bad_config", message)
}

pub(crate) fn private_text(path: &Path) -> Result<String, Error> {
    use std::io::Read;
    let error = |why: &str| refused(format!("{}: {why}", path.display()));
    let file = std::fs::File::open(path).map_err(|e| error(&e.to_string()))?;
    let metadata = file.metadata().map_err(|e| error(&e.to_string()))?;
    if !metadata.is_file() || metadata.len() > 1_048_576 {
        return Err(error("expected a regular file of at most 1 MiB"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid reads the process identity and does not fail.
        if metadata.mode() & 0o077 != 0 || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(error("expected a private file owned by the node user"));
        }
    }
    let mut text = String::new();
    file.take(1_048_577)
        .read_to_string(&mut text)
        .map_err(|e| error(&e.to_string()))?;
    if text.len() > 1_048_576 {
        return Err(error("expected a file of at most 1 MiB"));
    }
    Ok(text)
}

impl Config {
    /// Reads `path`; no file is an empty one.
    pub fn load(path: &Path) -> Result<Config, Error> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(refused(format!("reading {}: {e}", path.display()))),
        };
        Config::parse_file(&text, path.to_owned())
    }

    /// Reads a supplemental config from a private file owned by the node user.
    pub fn load_private(path: &Path) -> Result<Config, Error> {
        Self::parse_file(&private_text(path)?, path.to_owned())
    }

    /// A product instance's file at `path`, which must be there: its own
    /// section is `own`.
    pub(crate) fn of_product(own: &'static str, path: &Path) -> Result<Config, Error> {
        let said = |why: String| refused(format!("in {}: {why}", path.display()));
        let text = std::fs::read_to_string(path).map_err(|error| said(error.to_string()))?;
        Config::read(own, &text, path.to_owned()).map_err(|error| said(error.message))
    }

    /// `text` as the file [`FILE`] in `dir`.
    pub fn parse(text: &str, dir: PathBuf) -> Result<Config, Error> {
        Config::read(NODE, text, dir.join(FILE))
    }

    /// Reads text as a particular file, preserving the base for relative paths.
    pub fn parse_file(text: &str, path: PathBuf) -> Result<Config, Error> {
        Self::read(NODE, text, path.clone())
            .map_err(|e| refused(format!("in {}: {}", path.display(), e.message)))
    }

    fn read(own: &'static str, text: &str, file: PathBuf) -> Result<Config, Error> {
        let table: toml::Table = toml::from_str(text).map_err(|e| refused(e.to_string()))?;
        if let Some((name, _)) = table.iter().find(|(_, value)| !value.is_table()) {
            return Err(refused(format!("{name} is not a section")));
        }
        let config = Config { own, table, file };
        config.node()?;
        Ok(config)
    }

    /// The file it was read from.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// What `ahjo config show` answers: the file and each section's keys
    /// and values as the file has them, or only `section`'s. A section is
    /// the node's or one of `areas`; another is `unknown_section`.
    pub fn show(&self, section: Option<&str>, areas: &[&str]) -> Result<ConfigShown, Error> {
        let sections: toml::Table = match section {
            None => self.table.clone(),
            Some(name) if name == self.own || areas.contains(&name) => {
                let keys = self.table.get(name).cloned();
                [(name.to_string(), keys.unwrap_or(toml::Table::new().into()))]
                    .into_iter()
                    .collect()
            }
            Some(name) => {
                return Err(Error::new(
                    "unknown_section",
                    format!(
                        "no section [{name}]; the sections are {}, {}",
                        self.own,
                        areas.join(", ")
                    ),
                ));
            }
        };
        let sections = sections
            .into_iter()
            .map(|(name, table)| match serde_json::to_value(table) {
                Ok(serde_json::Value::Object(fields)) => Ok((name, fields)),
                Ok(_) => Err(Error::new(
                    "internal",
                    format!("config section [{name}] is not a table"),
                )),
                Err(error) => Err(Error::new(
                    "internal",
                    format!("cannot encode config section [{name}]: {error}"),
                )),
            })
            .collect::<Result<_, _>>()?;
        Ok(ConfigShown {
            path: self.file.clone(),
            sections,
        })
    }

    /// The node's own section.
    pub fn node(&self) -> Result<NodeSection, Error> {
        let node: NodeSection = self.section(NODE)?;
        for environment in node.ports.keys() {
            crate::identity::Ports::default()
                .set(&format!("{environment}=1"))
                .map_err(|e| refused(format!("node.ports: {e:#}")))?;
        }
        Ok(node)
    }

    pub(crate) fn connector_sets(&self, node: &NodeSection) -> Result<Vec<ConnectorSet>, Error> {
        let mut sets = node.connector_sets.clone();
        if let Some(path) = &node.connector_sets_file {
            let path = self.path(path);
            let extra: ConnectorSetsFile =
                toml::from_str(&private_text(&path)?).map_err(|error| {
                    refused(format!("invalid connector sets file: {}", error.message()))
                })?;
            sets.extend(extra.connector_sets);
        }
        Ok(sets)
    }

    /// The section `name`, but its `enabled`, read as `T`; an absent section
    /// is an empty one. `T` says which keys there are, and is best
    /// `#[serde(default, deny_unknown_fields)]`.
    pub fn section<T: DeserializeOwned>(&self, name: &str) -> Result<T, Error> {
        let mut table = match self.table.get(name) {
            Some(toml::Value::Table(table)) => table.clone(),
            _ => toml::Table::new(),
        };
        table.remove(ENABLED);
        T::deserialize(toml::Value::Table(table)).map_err(|e| refused(format!("[{name}]: {e}")))
    }

    /// Whether the section leaves its area on: unless it says
    /// `enabled = false`.
    pub fn enabled(&self, name: &str) -> Result<bool, Error> {
        match self.table.get(name).and_then(|s| s.get(ENABLED)) {
            None => Ok(true),
            Some(toml::Value::Boolean(on)) => Ok(*on),
            Some(_) => Err(refused(format!("[{name}] enabled is true or false"))),
        }
    }

    /// Refuses a section that is neither the node's nor one of `areas`.
    pub fn known(&self, areas: &[&str]) -> Result<(), Error> {
        match self
            .table
            .keys()
            .find(|name| *name != self.own && !areas.contains(&name.as_str()))
        {
            Some(name) => Err(refused(format!(
                "no section [{name}]; the sections are {}, {}",
                self.own,
                areas.join(", ")
            ))),
            None => Ok(()),
        }
    }

    /// A path as the file means it: `~` the home folder, a relative path in
    /// the file's folder. With no home known, `~` is a place that cannot
    /// exist, so reading it fails rather than finding another file.
    pub fn path(&self, path: &Path) -> PathBuf {
        self.path_with(path, home())
    }

    /// The path of something to withhold: refused where [`Config::path`]
    /// would give a place that cannot exist, which withholds nothing.
    pub fn withheld_path(&self, path: &Path) -> anyhow::Result<PathBuf> {
        self.withheld_path_with(path, home())
    }

    fn withheld_path_with(&self, path: &Path, home: Option<PathBuf>) -> anyhow::Result<PathBuf> {
        anyhow::ensure!(
            home.is_some() || !path.starts_with("~"),
            "{} is to be withheld, but no home folder is known: set HOME",
            path.display()
        );
        Ok(self.path_with(path, home))
    }

    fn path_with(&self, path: &Path, home: Option<PathBuf>) -> PathBuf {
        match (path.strip_prefix("~"), home) {
            (Ok(rest), Some(home)) => home.join(rest),
            // Below the config file, which is no folder.
            (Ok(_), None) => self.file.join(path),
            _ if path.is_relative() => self.file.parent().unwrap_or(Path::new(".")).join(path),
            _ => path.to_owned(),
        }
    }
}

/// The home folder the environment names; an empty name is none.
pub(crate) fn home() -> Option<PathBuf> {
    (["HOME", "USERPROFILE"].iter())
        .filter_map(std::env::var_os)
        .find(|home| !home.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Lights {
        bulb: Option<PathBuf>,
        rooms: Vec<PathBuf>,
        brightness: u8,
    }

    #[test]
    fn every_section_reads_and_relative_paths_live_beside_the_file() {
        let dir = std::env::temp_dir().join(format!("ahjo-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        // An absolute folder on this platform, as a TOML literal string.
        let srv = if cfg!(windows) { r"C:\srv" } else { "/srv" };
        std::fs::write(
            &path,
            format!(
                r#"
[node]
listen = "127.0.0.1:7310"
ports = {{ windows = 7311 }}
[lights]
enabled = false
bulb = "bulb.conf"
rooms = ['{srv}', "notes", "~/notes"]
"#
            ),
        )
        .unwrap();
        let config = Config::load(&path).unwrap();
        let node = config.node().unwrap();
        assert_eq!(node.listen.as_deref(), Some("127.0.0.1:7310"));
        assert_eq!(node.ports["windows"], 7311);
        let lights: Lights = config.section("lights").unwrap();
        assert!(!config.enabled("lights").unwrap());
        assert!(config.enabled("absent").unwrap());
        assert_eq!(config.path(&lights.bulb.unwrap()), dir.join("bulb.conf"));
        let home = PathBuf::from(
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .unwrap(),
        );
        let rooms: Vec<PathBuf> = lights.rooms.iter().map(|p| config.path(p)).collect();
        assert_eq!(
            rooms,
            [PathBuf::from(srv), dir.join("notes"), home.join("notes")]
        );
        // With no home, `~/notes` is not the folder `~` beside the file.
        std::fs::create_dir(dir.join("~")).unwrap();
        std::fs::write(dir.join("~/notes"), "").unwrap();
        let homeless = config.path_with(Path::new("~/notes"), None);
        assert!(std::fs::read(&homeless).is_err());
        assert!(std::fs::create_dir_all(&homeless).is_err());
        let withheld = |path: &str| config.withheld_path_with(Path::new(path), None);
        assert!(withheld("~/notes").is_err(), "it would withhold nothing");
        assert_eq!(withheld("notes").unwrap(), dir.join("notes"));
        let absent = Config::load(&dir.join("absent.toml")).unwrap();
        assert_eq!(absent.node().unwrap(), NodeSection::default());
        assert_eq!(absent.section::<Lights>("lights").unwrap().brightness, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn show_answers_the_file_and_its_sections_as_read() {
        let config =
            Config::parse("[lights]\nrooms = [\"a\"]\n", PathBuf::from("/etc/ahjo")).unwrap();
        let all = serde_json::to_value(config.show(None, &["lights", "dark"]).unwrap()).unwrap();
        assert_eq!(
            all["path"],
            Path::new("/etc/ahjo").join(FILE).to_str().unwrap()
        );
        assert_eq!(
            all["sections"],
            serde_json::json!({"lights": {"rooms": ["a"]}})
        );
        let dark =
            serde_json::to_value(config.show(Some("dark"), &["lights", "dark"]).unwrap()).unwrap();
        assert_eq!(dark["sections"], serde_json::json!({"dark": {}}));
        let unknown = config.show(Some("nodes"), &["lights"]).unwrap_err();
        assert_eq!(unknown.code, "unknown_section");
    }

    #[test]
    fn a_typo_or_a_wrong_value_is_refused() {
        let parse = |text: &str| Config::parse(text, PathBuf::from("/"));
        assert!(parse("[node]\nlisen = \"x\"").is_err());
        assert!(parse("[node]\nports = { windows = \"x\" }").is_err());
        assert!(parse("[node]\nports = { mars = 1 }").is_err());
        assert!(parse("listen = 1").is_err());
        let config = parse("[nodes]\nlisten = \"x\"\n[lights]\nbrightnes = 3").unwrap();
        let error = config.known(&["lights"]).unwrap_err();
        assert_eq!(error.code, "bad_config");
        assert!(error.message.contains("[nodes]"), "{}", error.message);
        assert!(config.section::<Lights>("lights").is_err());
        let wrong = parse("[lights]\nenabled = \"no\"").unwrap();
        assert!(wrong.enabled("lights").is_err());
    }
}
