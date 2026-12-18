//! The software reading: what is installed on the machine, what is behind
//! and which copies on the user's `PATH` stand in front of newer ones.
//! One read command, `software_show`, answers it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Read what software this machine has: Ubuntu's pending updates (and how
/// many come from a security origin), whether a restart is needed and the
/// kernel; Homebrew's outdated formulae; npm globals behind; the
/// versions of the coding harnesses (claude, codex) and their tools;
/// commands on the user's login `PATH` whose first copy is older than one
/// later on it (shadowed); and the boot check's findings. A reading is
/// reused for up to an hour and taken anew at most once a minute; each
/// part that cannot be read says why in `not_read`. No part of it changes
/// the machine: apt's lists are read as they are, without updating them.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SoftwareShow {
    /// Read again now instead of answering with a reading up to an hour
    /// old. Not done, and `fresh_refused` says why, when the reading is
    /// under a minute old or a new one is being taken.
    pub fresh: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct SoftwareShown {
    pub node: String,
    /// When this reading was taken, Unix ms.
    pub read_at: u64,
    /// How old the reading was when answered, in seconds.
    pub age_seconds: u64,
    /// Why `fresh` was asked for and no new reading taken: one was taken
    /// less than a minute ago, or one is being taken now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_refused: Option<String>,
    /// Whether a newer reading is being taken as this one is answered.
    pub is_reading_again: bool,
    /// The `PATH` the programs were found and run on.
    pub path: SoftwarePath,
    pub ubuntu: Ubuntu,
    pub homebrew: Probed<BrewOutdated>,
    pub npm: Probed<NpmBehind>,
    /// The agent harnesses, then the tools agents use, each whether or not
    /// it is installed.
    pub tools: Vec<SoftwareTool>,
    /// Commands whose first copy on `PATH` is older than a later one.
    pub shadowed: Vec<ShadowedCommand>,
    /// Commands with several copies on `PATH` whose first copy has no
    /// version to read (one put in place by hand, not by a package
    /// manager or a harness of the reading's), so it was not compared.
    pub not_compared: Vec<NotCompared>,
    pub boot_check: Probed<BootCheck>,
}

/// A part of the reading: what was read, or why it was not.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Probed<T> {
    Read(T),
    NotRead(String),
}

impl<T> Probed<T> {
    pub fn read(&self) -> Option<&T> {
        match self {
            Probed::Read(read) => Some(read),
            Probed::NotRead(_) => None,
        }
    }
}

/// The directories programs were looked up in, first first.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct SoftwarePath {
    pub dirs: Vec<String>,
    /// Whether `dirs` is the user's login shell's `PATH`. When it could
    /// not be read, `dirs` is the node's own and `not_read` says why.
    pub is_login: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_read: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct Ubuntu {
    /// The running kernel's release.
    pub kernel: Option<String>,
    /// Whether the system asks for a restart (`/var/run/reboot-required`).
    pub is_restart_needed: bool,
    /// The packages that asked for it, where the system names them.
    pub restart_for: Vec<String>,
    /// What apt's lists, as last updated, offer to upgrade.
    pub updates: Probed<AptUpdates>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct AptUpdates {
    /// How many of `packages` come from a security origin.
    pub security: usize,
    pub packages: Vec<AptUpdate>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct AptUpdate {
    pub package: String,
    pub installed: String,
    pub available: String,
    pub is_security: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct BrewOutdated {
    pub formulae: Vec<BrewFormula>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct BrewFormula {
    pub name: String,
    pub installed: String,
    pub available: String,
    /// Pinned with `brew pin`: an upgrade leaves it as it is.
    pub is_pinned: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct NpmBehind {
    pub packages: Vec<NpmPackage>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct NpmPackage {
    pub name: String,
    pub installed: String,
    pub latest: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SoftwareToolKind {
    /// An agent harness: claude, codex and the rest.
    Harness,
    /// A tool agents use: git, gh, node and the rest.
    Tool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct SoftwareTool {
    pub name: String,
    pub kind: SoftwareToolKind,
    /// The first copy on `PATH`; none when it is not installed.
    pub path: Option<String>,
    pub version: Option<String>,
    /// Why the installed copy's version could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_read: Option<String>,
}

/// A command whose first copy on `PATH` is older than a later copy.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct ShadowedCommand {
    pub name: String,
    /// The copy that runs.
    pub first: CommandCopy,
    /// The newest copy later on `PATH`.
    pub newer: CommandCopy,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct CommandCopy {
    pub path: String,
    pub version: String,
    pub version_from: VersionSource,
}

/// A command whose first copy on `PATH` could not be dated.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct NotCompared {
    pub name: String,
    /// The copy that runs.
    pub first: String,
    /// Why its version could not be read.
    pub reason: String,
}

/// Where a copy's version was read.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VersionSource {
    /// The program's own `--version`: only the harnesses and tools.
    Program,
    /// Its path, such as Homebrew's `Cellar/<formula>/<version>`.
    Path,
    /// The Debian package that installed it, without the distribution's
    /// revision.
    Package,
}

/// The boot check's last report (`/srv/data/landmass-host/boot-check.txt`).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct BootCheck {
    /// When it was written, Unix ms.
    pub checked_at: u64,
    /// One finding a line; none when startup matched.
    pub findings: Vec<String>,
    /// Each of `findings`, in the same order, as what is wrong in a few
    /// words naming no path: `Freehand skills link differs`. Empty from a
    /// node that does not give them: then each finding's line stands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub says: Vec<String>,
}

impl BootCheck {
    /// Each finding's few words, or its line where none were given.
    pub fn said(&self) -> impl Iterator<Item = (&str, &str)> {
        self.findings.iter().enumerate().map(|(i, line)| {
            let says = self.says.get(i).map_or(line.as_str(), String::as_str);
            (says, line.as_str())
        })
    }
}

/// The longest a reading takes: its probes run side by side, the slowest
/// (npm asking its registry) given a minute.
const SOFTWARE_WAIT: Duration = Duration::from_secs(90);

ahjo_core::typed_commands! {
    names NAMES;
    SoftwareShow => "software_show", SoftwareShown, timeout SOFTWARE_WAIT;
}
