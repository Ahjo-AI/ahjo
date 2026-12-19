//! Processes: everything set up to run on the machine, read from the
//! machine itself, each under the project that owns it. One row is one
//! thing that runs: a service, or a timer or path unit together with the
//! service it starts, or a task the Windows side records.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Whose systemd holds a process, or the Windows side.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum ProcessManager {
    /// The system's: `system`.
    System,
    /// The manager of the user the node runs as: `user`.
    User,
    /// Another user's manager, which the node sees only from outside:
    /// `user:doubtfire`.
    OtherUser(String),
    /// A Windows task, as the host's setup records it: `windows`.
    Windows,
}

impl ProcessManager {
    /// Its word in a process's id.
    pub fn word(&self) -> String {
        match self {
            ProcessManager::System => "system".into(),
            ProcessManager::User => "user".into(),
            ProcessManager::OtherUser(user) => format!("user:{user}"),
            ProcessManager::Windows => "windows".into(),
        }
    }

    pub fn parse(word: &str) -> Option<ProcessManager> {
        match word {
            "system" => Some(ProcessManager::System),
            "user" => Some(ProcessManager::User),
            "windows" => Some(ProcessManager::Windows),
            _ => word
                .strip_prefix("user:")
                .filter(|user| !user.is_empty() && !user.contains('/'))
                .map(|user| ProcessManager::OtherUser(user.to_owned())),
        }
    }
}

impl From<ProcessManager> for String {
    fn from(m: ProcessManager) -> String {
        m.word()
    }
}

impl TryFrom<String> for ProcessManager {
    type Error = String;
    fn try_from(word: String) -> Result<Self, String> {
        ProcessManager::parse(&word).ok_or_else(|| format!("no manager {word:?}"))
    }
}

impl JsonSchema for ProcessManager {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ProcessManager".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut schema = String::json_schema(generator);
        schema.insert(
            "description".into(),
            "`system`, `user` (the node's own), `user:<name>` or `windows`".into(),
        );
        schema
    }
}

/// A process's id: its manager's word and its unit, `user/gallery.service`,
/// `system/ssh.service`, `windows/WSL Ubuntu-chrote Autostart`.
pub fn process_id(manager: &ProcessManager, unit: &str) -> String {
    format!("{}/{unit}", manager.word())
}

/// A process id's manager and unit.
pub fn parse_process_id(id: &str) -> Option<(ProcessManager, &str)> {
    let (manager, unit) = id.split_once('/')?;
    let manager = ProcessManager::parse(manager)?;
    (!unit.is_empty()).then_some((manager, unit))
}

/// What kind of thing runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProcessKind {
    /// A service that runs until it is stopped or ends.
    Service,
    /// A timer and the service it starts at its times: a scheduled job.
    Timer,
    /// A path unit and the service it starts when its path changes.
    Path,
    /// A Windows task, as recorded: no live state.
    Windows,
}

/// Where a process stands, in a few words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProcessState {
    /// It runs: a service, or the work a timer or path started.
    Running,
    /// A timer waiting for its next time.
    Waiting,
    /// A path unit watching for its change.
    Watching,
    /// It failed, or its last run did.
    Failed,
    /// It is stopped, and its last run ended well.
    Stopped,
    Starting,
    Stopping,
    /// The node cannot see how it is (another user's manager, which says
    /// only whether something runs).
    Unknown,
    /// A Windows task: recorded, with no live state.
    Recorded,
}

impl ProcessState {
    pub fn word(self) -> &'static str {
        match self {
            ProcessState::Running => "running",
            ProcessState::Waiting => "waiting",
            ProcessState::Watching => "watching",
            ProcessState::Failed => "failed",
            ProcessState::Stopped => "stopped",
            ProcessState::Starting => "starting",
            ProcessState::Stopping => "stopping",
            ProcessState::Unknown => "unknown",
            ProcessState::Recorded => "recorded",
        }
    }

    /// Still moving: a read later may find it elsewhere.
    pub fn moving(self) -> bool {
        matches!(self, ProcessState::Starting | ProcessState::Stopping)
    }
}

/// The owner a distribution's unit is shown under.
pub const DISTRIBUTION: &str = "system";

/// One thing set up to run on the machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Process {
    /// Its manager and unit: `user/gallery.service` ([`process_id`]).
    pub id: String,
    pub manager: ProcessManager,
    /// The unit the row stands for: the timer or path unit of a scheduled
    /// or watching job, the task's name on the Windows side.
    pub unit: String,
    /// What it is called on the page: its unit without the suffix, an
    /// instance before its template (`laptop desk` for `desk@laptop`).
    pub name: String,
    pub kind: ProcessKind,
    /// The project whose folder holds its unit file; [`DISTRIBUTION`] for
    /// the distribution's; none when not known (a transient unit) and for
    /// a private workspace's unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Its unit's `Description=`, or the task's. A private workspace's
    /// names no path, and a private transient unit's, which is its
    /// command line, is empty: such a unit is titled by its name.
    #[serde(default)]
    pub description: String,
    pub state: ProcessState,
    /// systemd's finer word for the unit doing the work (`running`,
    /// `dead`, `auto-restart`), if any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
    /// How the work's last run ended, in systemd's word (`success`,
    /// `exit-code`, `oom-kill`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub result: String,
    /// The memory its work holds now, bytes; none while it does not run or
    /// where it is not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
    /// The unit a timer or path starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts: Option<String>,
    /// When a timer starts it, or what a path watches, or when a task
    /// runs, in their files' words: `OnCalendar=*-*-* 05:30:00`,
    /// `PathChanged=%h/inbox`, `at boot`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<String>,
    /// Set up but off: stopped, its last run ended well, and nothing
    /// starts it at boot.
    #[serde(default)]
    pub off: bool,
    /// Whether the node starts, stops and restarts it.
    pub controllable: bool,
    /// Why it is not controllable, or why it may start but not stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    /// It holds terminal sessions (a tmux server runs in it): it starts,
    /// and is never stopped or restarted from here.
    #[serde(default)]
    pub holds_sessions: bool,
    /// It runs the node that answers: it starts, and is never stopped or
    /// restarted from here, which would cut off whoever asked.
    #[serde(default)]
    pub holds_node: bool,
    /// When its work entered its state, Unix ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// How often systemd restarted its work on its own.
    #[serde(default)]
    pub restarts: u32,
}

impl Process {
    /// Whether it may be stopped or restarted: controllable, holding no
    /// session and not running the node.
    pub fn stoppable(&self) -> bool {
        self.controllable && !self.holds_sessions && !self.holds_node
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_names_its_manager_and_unit() {
        let other = ProcessManager::OtherUser("doubtfire".into());
        let id = process_id(&other, "hermes-gateway.service");
        assert_eq!(id, "user:doubtfire/hermes-gateway.service");
        assert_eq!(
            parse_process_id(&id),
            Some((other, "hermes-gateway.service"))
        );
        assert_eq!(
            parse_process_id("windows/WSL Ubuntu-chrote Autostart"),
            Some((ProcessManager::Windows, "WSL Ubuntu-chrote Autostart"))
        );
        assert_eq!(parse_process_id("gallery.service"), None);
        assert_eq!(parse_process_id("user/"), None);
        assert_eq!(parse_process_id("user:/x.service"), None);
        let json = serde_json::to_string(&ProcessManager::System).unwrap();
        assert_eq!(json, "\"system\"");
    }
}
