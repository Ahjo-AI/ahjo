//! What happened on the machine: units that failed or were restarted,
//! units the host's setup added, removed or renamed, boots, heavy jobs
//! that failed or were stopped for memory, and software findings. One read
//! command, `event_list`, answers it from the sources that already keep
//! these, read when asked; nothing is copied or kept for it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How far back the events reach when no `from` is given, and how far
/// back a source must hold for its `holds_from` to be left out: 90 days.
pub const EVENTS_BACK: u64 = 90 * 24 * 3_600_000;

/// How many events an answer gives when `limit` does not say.
pub const EVENTS_LIMIT: usize = 200;

/// The most events one answer gives.
pub const EVENTS_MOST: usize = 5000;

/// List what happened on this machine, newest first: units that failed or
/// that systemd restarted on its own (from the systemd journal), units the
/// host's setup added, removed, renamed or changed (from `boot.toml`'s
/// history),
/// the machine's boots (the journal's list of boots), heavy and GPU jobs
/// that failed or were stopped for memory (Host's records), and software
/// findings (the boot check, and the software reading when one was taken).
/// Each event has an `id` that stays the same however often it is read,
/// and its `source`. A restart that systemd logs in several lines is one
/// event. Read from those sources when asked, so it reaches only as far
/// back as each keeps: `sources` says, for each, the oldest time it holds
/// when that is less than 90 days ago, or why it could not be read. A
/// private workspace's unit is named with its state and never with what it
/// logged or a path.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventList {
    /// The window's start, Unix ms. Defaults to 90 days ago.
    pub from: Option<u64>,
    /// The window's end, Unix ms, not included. Defaults to now.
    pub until: Option<u64>,
    /// Only these kinds. Defaults to every kind.
    pub kinds: Option<Vec<MachineEventKind>>,
    /// Only one unit's events: its process id from `process list`
    /// (`user/gallery.service`, only that systemd's; a timer's also gives
    /// its service's) or its unit's name (`gallery.service`, any systemd's).
    pub unit: Option<String>,
    /// How many events to give, newest first. Defaults to 200, for a chat to
    /// the 20 newest; more than 5000 is refused.
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct EventsListed {
    pub node: String,
    /// The window read, Unix ms: from `from` up to, not including, `until`.
    pub from: u64,
    pub until: u64,
    /// Newest first.
    pub events: Vec<MachineEvent>,
    /// How many more events the window holds than `limit` gave.
    pub left_out: usize,
    /// Each source read for the kinds asked: how far back it reaches, or
    /// why it could not be read.
    pub sources: Vec<EventSourceRead>,
    /// What this summary leaves out, and what gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortened: Option<String>,
}

/// One thing that happened on the machine.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct MachineEvent {
    /// Stays the same each time the event is read: the journal's cursor of
    /// its first line (`journal:<cursor>`), the boot's id (`boot:<id>`),
    /// the commit and unit (`setup:<commit>:<process id>`), the record's
    /// group or claim (`group:<id>`, `claim:<id>`), or the finding
    /// (`boot-check:…`, `software:…`).
    pub id: String,
    pub source: MachineEventSource,
    /// When it happened, Unix ms.
    pub at: u64,
    pub kind: MachineEventKind,
    /// The unit it is about: `gallery.service`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Whose systemd the unit is, where that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<crate::ProcessManager>,
    /// The process id the unit shows as in `process list`, when it is one
    /// now: a timer's for its service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    /// The project that owns the unit or job, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// One line for a list: `gallery failed: exit-code`.
    pub text: String,
    /// The whole of what the source says of it, in sentences.
    pub detail: String,
    /// The unit or job is a private workspace's (or that could not be
    /// told): `text` and `detail` give only its name and state.
    #[serde(default)]
    pub is_private: bool,
}

/// What kind of thing happened.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MachineEventKind {
    /// A unit failed and was not restarted.
    Failure,
    /// systemd restarted a unit on its own, after it failed or ended.
    Restart,
    /// The host's setup began to start a unit.
    Added,
    /// The host's setup stopped naming a unit.
    Removed,
    /// The host's setup renamed a unit (the same file under a new name),
    /// or changed its file or whether it starts at boot or is masked.
    Changed,
    /// The machine started.
    Boot,
    /// A heavy or GPU job failed or was stopped for memory.
    Job,
    /// A finding of the boot check or the software reading.
    Software,
}

/// Where an event was read.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MachineEventSource {
    /// The systemd journal: the user's and the system's.
    SystemdJournal,
    /// The journal's list of boots.
    BootList,
    /// The history of the host's setup: `boot.toml`'s commits.
    SetupHistory,
    /// Host's records of heavy and GPU jobs (`groups.jsonl`,
    /// `attribution.jsonl`, `claims.jsonl`).
    JobRecords,
    /// The boot check's last report.
    BootCheck,
    /// The software reading kept on the node.
    SoftwareReading,
}

/// How far back one source reaches, or why it was not read.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct EventSourceRead {
    pub source: MachineEventSource,
    /// The oldest time it holds, Unix ms, when that is less than 90 days
    /// ago: nothing before it is known. None when it holds 90 days or more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds_from: Option<u64>,
    /// Why it was not read, or not all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_read: Option<String>,
}

/// The journal, the setup's history and the records are read side by side,
/// each with a deadline of its own.
const EVENTS_WAIT: Duration = Duration::from_secs(60);

ahjo_core::typed_commands! {
    names NAMES;
    EventList => "event_list", EventsListed, timeout EVENTS_WAIT;
}
