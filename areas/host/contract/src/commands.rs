//! Host, process, service and timer commands shared by the node and the
//! Machine and Processes pages.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::{Event, Facts, HostTimer, HostTimerScope, Outcome, Process, Reading, Service};

/// Read this node's host facts and current reading.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostShow {
    /// Include the heaviest processes and recent events.
    pub full: Option<bool>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HostShown {
    pub facts: Facts,
    pub latest: Reading,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<Event>>,
    pub node: String,
}

/// List everything set up to run on this machine, each under the project
/// that owns it: the services, timers and path units of the system's
/// systemd, of the node's user and of the other users the host's setup
/// names (seen from outside: running or not), and the Windows Task Scheduler
/// jobs the setup records, with no live state. A timer or path unit is one row
/// with the service it starts. Units with no unit file are left out, and
/// so are the distribution's own unless the setup's boot record names them.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessList {}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ProcessesListed {
    pub node: String,
    pub processes: Vec<Process>,
    /// What could not be read, such as one manager's units.
    pub errors: Vec<String>,
}

/// Show one process as it is now.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessShow {
    /// The process id from `process list`: `user/gallery.service`.
    pub id: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ProcessShown {
    pub node: String,
    pub process: Process,
}

/// Start a process. A timer's or path unit's starts the service it
/// starts, now: the timer keeps its times.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessStart {
    /// The process id from `process list`.
    pub id: String,
}

/// Stop a process: a timer's or path unit's stops the work it started,
/// never the timer or path. One that holds sessions is refused.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessStop {
    /// The process id from `process list`.
    pub id: String,
}

/// Stop a process and start it again (a timer's or path unit's: the work
/// it started). One that holds sessions is refused.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessRestart {
    /// The process id from `process list`.
    pub id: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ProcessActed {
    pub node: String,
    pub process: Process,
    pub errors: Vec<String>,
    pub outcome: Outcome,
}

/// List this node's services and their state: the processes that are
/// services (`process list` has timers and path units too).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceList {}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ServicesListed {
    pub node: String,
    pub services: Vec<Service>,
    /// What could not be read, such as one manager's units: its services
    /// are missing here. An older node says nothing of it.
    #[serde(default)]
    pub errors: Vec<String>,
}

/// Show one service and the state of its unit.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceShow {
    /// The service id from `service list`: `user/gallery.service`.
    pub id: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ServiceShown {
    pub node: String,
    pub service: Service,
}

/// Start a service.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceStart {
    /// The service id from `service list`: `user/gallery.service`.
    pub id: String,
}

/// Stop a service. One that holds sessions is refused.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceStop {
    /// The service id from `service list`: `user/gallery.service`.
    pub id: String,
}

/// Stop a service, then start it. One that holds sessions is refused.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceRestart {
    /// The service id from `service list`: `user/gallery.service`.
    pub id: String,
}

const ACTION_WAIT: Duration = Duration::from_secs(50);
/// The most a list of processes waits for systemd: each call has a
/// deadline of its own, and three follow one another.
const PROCESS_WAIT: Duration = Duration::from_secs(50);

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ServiceActed {
    pub node: String,
    pub service: Service,
    pub errors: Vec<String>,
    pub outcome: Outcome,
}

/// Read the last lines a service logged, oldest first. A private
/// workspace's unit is refused (`private`), and so is every unit until
/// the private workspaces' list exists: a node with none needs one
/// saying `{"roots":[]}`.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceRead {
    /// The service id from `service list`: `user/gallery.service`.
    pub id: String,
    /// How many lines to read. Defaults to 40 and is capped at 200.
    pub lines: Option<usize>,
    /// Only what one activation logged: its `invocation` from `timer list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation: Option<String>,
}

/// List the host's own systemd timers (transient ones too; not the
/// distribution's), as `process list` finds them, with their activations
/// whose start is in a window, day by day: past ones from the journal,
/// with how they ended, and coming ones from systemd's next and calendar.
/// A day with more than 12 is frequent: it gives exact done and failed
/// counts and lists only the running one, the newest 12 failures and the
/// newest past one.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimerList {
    /// The window's start, Unix ms. Defaults to a day ago.
    pub from: Option<u64>,
    /// The window's end, Unix ms, not included. Defaults to a week ahead.
    pub until: Option<u64>,
    /// The IANA zone whose days the activations are grouped in:
    /// `Europe/Helsinki`. Defaults to the node's own.
    pub zone: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct TimersListed {
    pub node: String,
    /// The window read, Unix ms: from `from` up to, not including, `until`.
    pub from: u64,
    pub until: u64,
    pub timers: Vec<HostTimer>,
    /// What could not be read, such as one manager's timers.
    pub errors: Vec<String>,
    /// The managers none of whose timers could be read, so that none
    /// listed is not taken for none there. Not said by an older node,
    /// whose `errors` may mean that too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread: Option<Vec<HostTimerScope>>,
}

/// The most a timer list waits for systemd: each call has a deadline of
/// its own, and three follow one another.
const TIMER_WAIT: Duration = Duration::from_secs(40);

/// Show this machine's load hour by hour: each hour's processor, Linux
/// and Windows memory, graphics card and memory or disk pressure, its
/// out-of-memory kills, and its use split into agent harnesses, desks,
/// heavy jobs, services and the rest, and system (page cache is not
/// counted as used), with the machine's restarts. Hours come from their
/// summaries, never the series; `--hour` gives that one hour minute by
/// minute.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LoadShow {
    /// How many days back from now, 1 to 31. Defaults to 8.
    pub days: Option<u32>,
    /// An hour's start, Unix ms: that hour minute by minute instead.
    pub hour: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct LoadShown {
    pub node: String,
    /// The span asked about, Unix ms: on the hour, the last one the
    /// current, unfinished hour.
    pub from: u64,
    pub until: u64,
    /// The machine's processor threads: what 100 percent of the processor is.
    pub threads: usize,
    /// The hours the records hold in the span, oldest first; an hour the
    /// records do not hold (the node was off, or the records had not begun)
    /// is not listed. The current hour is as far as it has gone.
    pub hours: Vec<crate::record::HourLoad>,
    /// The first hour summed, Unix ms; `None` while the hours are still
    /// being counted.
    pub recorded_from: Option<u64>,
    /// When the machine started, from the journal's list of boots, in the
    /// span; why that list could not be read in `restarts_unread`.
    pub restarts: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarts_unread: Option<String>,
    /// When the machine was up, from the same list: each boot's first and
    /// last line in the journal, in ms, for the boots that reach into the
    /// span and the last before it. After the first boot's start and
    /// outside them all, the machine was off; an hour inside one with no
    /// load recorded was up but not measured. Before the first, the
    /// journal does not say. Empty when the list could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub up: Vec<[u64; 2]>,
    /// Why no heavy job is named by its project folder: the list of
    /// private workspaces could not be read, so each is told only as a
    /// heavy job. While it reads, a job under a private workspace is told
    /// as one and the others by their folder's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heavy_unnamed: Option<String>,
    /// Why the hours since one could not be worked out are not shown yet:
    /// the meter holds them, in order, and tries again when the hour ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours_held: Option<String>,
    /// With `--hour`: its minutes, oldest first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<Vec<crate::record::MinuteLoad>>,
}

/// Reading an hour minute by minute reads a day of the records.
const LOAD_WAIT: Duration = Duration::from_secs(30);

ahjo_core::typed_commands! {
    names NAMES;
    HostShow => "host_show", HostShown;
    ProcessList => "process_list", ProcessesListed, timeout PROCESS_WAIT;
    ProcessShow => "process_show", ProcessShown, timeout PROCESS_WAIT;
    ProcessStart => "process_start", ProcessActed, timeout ACTION_WAIT;
    ProcessStop => "process_stop", ProcessActed, timeout ACTION_WAIT;
    ProcessRestart => "process_restart", ProcessActed, timeout ACTION_WAIT;
    ServiceList => "service_list", ServicesListed, timeout PROCESS_WAIT;
    ServiceShow => "service_show", ServiceShown, timeout PROCESS_WAIT;
    ServiceStart => "service_start", ServiceActed, timeout ACTION_WAIT;
    ServiceStop => "service_stop", ServiceActed, timeout ACTION_WAIT;
    ServiceRestart => "service_restart", ServiceActed, timeout ACTION_WAIT;
    ServiceRead => "service_read", ServiceLogged, timeout PROCESS_WAIT;
    TimerList => "timer_list", TimersListed, timeout TIMER_WAIT;
    LoadShow => "load_show", LoadShown, timeout LOAD_WAIT;
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ServiceLogged {
    pub node: String,
    #[serde(flatten)]
    pub log: crate::ServiceLog,
}
