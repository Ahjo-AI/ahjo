//! What heavy, gpu-lock and Host were asked, and what they answered: the
//! lines of `/srv/data/host/claims.jsonl`, beside what the meter measures
//! ([`crate::record`]). Replay reads them to try another rule on what
//! really ran.
//!
//! Host's lines (`by` is `host`) are written by its admission ledger
//! (`areas/host/node/src/admission`), which `ahjo host run` and
//! `ahjo host change` ask. Heavy and gpu-lock still give out this machine's room.
//! The other writers are `/srv`'s own tools, in Python: `/srv/tools/heavy/heavy`
//! and `/srv/gpu-lock/gpu_claims.py`, through
//! `/srv/tools/heavy/host_claims.py`. `tests/claims-sample.jsonl` in this
//! crate is made from runs of the two; `test_host_claims.py` beside the
//! recorder holds the tools to it, and the test here reads it back. Change
//! the two together.
//!
//! A **claim** is one request for room, from the asking to its end:
//! `asked`, `waited` once for each kind of reason, then `granted` or
//! `refused`, and `released`. What a reader must know:
//!
//! - heavy becomes the job it admits, so it writes no `released`. The end
//!   of its claim is the end of the group whose unit `granted` names, in
//!   `groups.jsonl`. A claim that took a slot alone (a Windows launcher)
//!   has no unit, and its end is not known.
//! - A claim with nothing after `asked` or `waited` belongs to an asker
//!   that went away without a word, at an unknown time, or whose last
//!   line could not be written. The same two hold for a gpu-lock claim
//!   granted and never released: its payload's group, where there is one,
//!   says when it ended.
//! - `granted` says there was room, not that the job ran. heavy's scope can
//!   still fail to start, and then no group carries the unit; a gpu-lock
//!   job can be cancelled before its payload starts, and then `released`
//!   has no `exit`. It has none for an `external` claim either.
//! - A request turned away before it queues (more than the pool holds, a
//!   bad option) leaves no line, and neither does a job started inside a
//!   job that already has room.
//! - Host writes `released` for every claim it granted, with `ended_by`,
//!   and `granted` names the scope the job was to start in. A crash can
//!   make it write a line twice: a reader drops the second of the same
//!   claim and event (for `waited`, of the same reason too).
//! - Host writes `changed` each time a job that has room gets more or less,
//!   between `granted` and `released`. A change that waited, or was refused,
//!   has no line of its own.
//! - The folder is its owner's alone, so another user's claims are not
//!   recorded; the meter still measures the memory heavy's pool uses.
//! - A line that could not be written is gone: the claim's next line
//!   counts it in `lost`. A heavy group with no claim lost them all. A
//!   line a full disk cut short does not parse, and may take the line
//!   after it along; an empty line is none. Lines of claims that ran at
//!   once can be out of order: `at` is the order.
//!
//! The record holds the program's name and never its arguments. heavy's
//! note and gpu-lock's purpose can carry a private prompt, so neither is
//! written here at all.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::record::{Measured, UserRef};

/// The version of the claims' shape, its own because its writers are. It
/// changes when a field is renamed or its meaning changes; an added
/// optional field leaves it as it is.
pub const CLAIMS_VERSION: u32 = 1;

/// A line of `claims.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimLine {
    pub v: u32,
    pub boot_id: String,
    /// The claim's own id, on each of its lines.
    pub claim: String,
    /// When the tool decided, not when it wrote the line.
    pub at: u64,
    /// Lines of this claim before this one that could not be written.
    pub lost: u32,
    #[serde(flatten)]
    pub event: ClaimEvent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ClaimEvent {
    Asked(Box<Asked>),
    /// The answer was "not yet", for the first time with this reason.
    Waited {
        reason: WaitReason,
        numbers: Option<WaitNumbers>,
        readings: Readings,
        /// Host's: it fits, and room is kept for a request before it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        behind_another: bool,
    },
    Granted {
        /// heavy's or Host's scope, the `unit` of a group the meter measures.
        unit: Option<String>,
        readings: Readings,
    },
    /// Host's: the job of a claim that has room has other room from here on.
    Changed {
        from: Room,
        to: Room,
        /// From the asking for the change to this.
        waited_ms: u64,
        readings: Readings,
    },
    Refused {
        why: Refusal,
        /// Host's: the limit it does not fit under, and by how much.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<WaitReason>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        numbers: Option<WaitNumbers>,
    },
    /// gpu-lock's or Host's claim ended: its payload and everything it
    /// started are gone. `exit` is the payload's exit code, 128 and the
    /// signal when a signal ended it.
    Released {
        exit: Option<i32>,
        /// On each of Host's, and on none of gpu-lock's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended_by: Option<EndedBy>,
        /// Host's: what the process that started the job saw of it, where it
        /// saw it end.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        measured: Option<JobMeasured>,
    },
}

/// What a job may have changed of its room: the rest of [`Needs`] stays as it
/// was granted. In bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Room {
    /// What is reserved.
    pub wsl_memory: u64,
    pub gpu: Option<GpuNeed>,
}

/// The most a job was seen to have, in bytes; null where it was not read. Its
/// last moment may have had more: its group goes as it ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobMeasured {
    /// Memory that could not be dropped.
    pub held: Option<u64>,
    /// All memory, file cache included.
    pub touched: Option<u64>,
    /// Swap and the files mapped into its processes, together: what it used
    /// beside `held`. The two may have been highest at different moments.
    pub swap_and_mapped: Option<u64>,
    /// It reached its ceiling, if only with file cache, so it may have wanted
    /// more than it held and touched.
    pub hit_ceiling: bool,
    /// The kernel ended a process of it for memory.
    pub killed_for_memory: bool,
}

/// How a claim of Host's came to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EndedBy {
    /// The job's own work ended, seen by the process that started it.
    #[serde(rename = "self")]
    Itself,
    /// It was given room and its starter gave that back unused.
    NotStarted,
    /// Its starter was gone, so nobody saw how it ended.
    Unknown,
}

/// Which tool was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AskedOf {
    Heavy,
    GpuLock,
    Host,
}

/// By which way in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AskedHow {
    /// `heavy run`: waits for a slot and memory, for as long as it takes.
    /// All of Host's: waits for everything it needs at once.
    Run,
    /// `heavy scope`: needs no slot, and gives up after a time.
    Scope,
    /// heavy's `acquire()`: a slot for a Windows launcher.
    Slot,
    /// `run_gpu_job.sh`.
    Wrapper,
    /// gpu-lock held by a process for itself.
    External,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Asked {
    pub by: AskedOf,
    pub how: AskedHow,
    /// The asking process. heavy's becomes the job's first process.
    pub pid: u32,
    /// The program's name, as the asker gave it.
    pub program: Measured<String>,
    pub user: UserRef,
    /// As in [`crate::record::GroupAttribution`].
    pub project_folder: Measured<String>,
    pub session: Measured<AskingSession>,
    /// The claim the asker's environment names: the job it runs in or came
    /// from. A GPU job's payload names its claim on the graphics card when it
    /// asks heavy for memory; a daemon that left a job names that job still.
    pub within: Option<String>,
    /// gpu-lock's priority when asked: 1 when the user waits for it.
    pub priority: Option<i64>,
    /// Host's: whose work it is, which is its place in the order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<ClaimClass>,
    /// Host's: what kind of work the asker said it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// What the asker said, null where it said nothing.
    pub declared: Needs,
    /// What the tool went by: what was declared, or its own default.
    pub applied: Needs,
    /// Host's: where each figure of `applied` came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_from: Option<AppliedFrom>,
    pub settings: Settings,
}

/// Where each figure in a claim's `applied` came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AppliedFrom {
    pub wsl_memory: FigureFrom,
    pub wsl_ceiling: FigureFrom,
    pub windows_memory: FigureFrom,
    pub gpu: FigureFrom,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FigureFrom {
    /// The asker said it, or said another figure that it follows from.
    Declared,
    /// Worked out from ended jobs of its kind.
    Estimated { estimator: String, version: u32 },
    /// Nobody knew more.
    Default,
}

/// The session the asker's environment names. Its tmux session's name is
/// on the group's attribution line, when the claim was granted. Each field
/// is written, null or not: `{"not_measured": ..}` is no session of nulls.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AskingSession {
    #[serde(deserialize_with = "Option::deserialize")]
    pub tmux_pane: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub harness: Option<String>,
    /// The harness's own id for the conversation.
    #[serde(deserialize_with = "Option::deserialize")]
    pub key: Option<String>,
}

/// Whose work a claim is for, first served first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClaimClass {
    User,
    Agent,
    CanWait,
}

/// Bytes; null where the tool has no say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Needs {
    /// What is reserved. heavy's `--memory`, which it makes the ceiling
    /// too.
    pub wsl_memory: Option<u64>,
    /// Host's: the most it may touch, enforced and not reserved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wsl_ceiling: Option<u64>,
    pub windows_memory: Option<u64>,
    pub gpu: Option<GpuNeed>,
    /// Host's: it uses every core.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_cores: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GpuNeed {
    /// The whole graphics card: what a job that declares nothing gets.
    Whole,
    Memory(u64),
}

/// What the tool decided by when it was asked, in bytes and milliseconds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Settings {
    Heavy {
        pool: u64,
        slots: u32,
        wsl_floor: u64,
        windows_floor: u64,
        /// How long a job admitted for Windows memory is taken not to have
        /// used it yet.
        windows_ramp_ms: u64,
        /// When a job waiting for memory goes to the front.
        front_after_ms: Option<u64>,
        gives_up_after_ms: Option<u64>,
    },
    GpuLock {
        /// Kept free on the card beside what is claimed.
        headroom: u64,
        /// How many later requests may pass the oldest.
        passes_max: u32,
    },
    Host {
        pool: u64,
        wsl_total: u64,
        wsl_floor: u64,
        windows_floor: u64,
        /// How long a granted job's Windows memory is taken as not yet
        /// used.
        windows_ramp_ms: u64,
        /// How many jobs that use every core run at once.
        all_core_jobs: u32,
        gpu_headroom: u64,
        /// When room begins to be kept for a waiting request.
        front_after_ms: u64,
        /// A request not repeated for this long is passed over.
        repeated_within_ms: u64,
    },
}

/// What the tool read for this answer, in bytes. heavy and gpu-lock stop
/// reading at the first limit that says wait.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Readings {
    Heavy {
        /// Memory in heavy's pool that cannot be dropped.
        pool_used: Measured<u64>,
        /// Reserved by running jobs and not yet used by them.
        pool_pending: Measured<u64>,
        wsl_available: Measured<u64>,
        windows_available: Measured<u64>,
        /// Declared by Windows jobs still taken to be growing.
        windows_ramping: Measured<u64>,
    },
    GpuLock {
        gpu_total: Measured<u64>,
        gpu_free: Measured<u64>,
        /// What gpu-lock shares out: the card's free memory when the first
        /// of the running jobs came, less the headroom.
        capacity: Measured<u64>,
        /// The running jobs' budgets. One that has the whole card counts 0.
        claimed: Measured<u64>,
        reserved_by_user: Measured<u64>,
        /// How many jobs run.
        running: Measured<u32>,
    },
    Host {
        /// What the granted jobs hold together that cannot be dropped, and
        /// what programs hold in the pool beside them: 0 for so little that
        /// it may be how the readings differ.
        pool_held: Measured<u64>,
        pool_other: Measured<u64>,
        wsl_available: Measured<u64>,
        windows_available: Measured<u64>,
        gpu_total: Measured<u64>,
        gpu_free: Measured<u64>,
        /// How many claims had room.
        granted: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WaitReason {
    /// heavy: no slot free.
    Slots,
    /// heavy: its pool is too full.
    Pool,
    /// heavy: a slice above the pool is too full.
    SliceAbove,
    /// Host: what the pool's jobs hold was not read.
    PoolSilent,
    WslFloor,
    /// Host: WSL's free memory was not read.
    WslSilent,
    WindowsFloor,
    /// Host: as many jobs that use every core run as may.
    Cores,
    /// heavy, Host: Windows did not say how much memory it has.
    WindowsSilent,
    /// gpu-lock, Host: the user reserved the card (for Host, all of it).
    GpuReservation,
    /// gpu-lock: another request goes first.
    GpuEarlierRequest,
    /// gpu-lock: a payload outlived its guardian.
    GpuOrphan,
    /// gpu-lock, Host: one of the two wants the whole card.
    GpuBusy,
    GpuMemory,
    /// gpu-lock, Host: the card did not say how much memory it has.
    GpuSilent,
    /// gpu-lock: something holds the lock without a claim.
    GpuUnmanaged,
    /// A reason this list does not name.
    Other,
}

/// heavy's or Host's sum behind a wait, in bytes (for `cores`, jobs):
/// `needed` counts the floor and what running jobs were promised, where the
/// reason does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WaitNumbers {
    pub needed: u64,
    /// Below zero when the pool holds more than its cap.
    pub available: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// `heavy scope` waited its time.
    NoRoomInTime,
    /// gpu-lock: more than the card has. Host: more than the machine has.
    AboveMachineLimit,
    /// Host: it waited its time, and would not fit even with every job
    /// that has room gone.
    DoesNotFitAlone,
    /// The asker was told to stop while it waited.
    AskerGaveUp,
    /// Host: its process was gone while it waited.
    AskerGone,
    /// The tool could not decide (its state unreadable, say).
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Written by `/srv/tools/heavy/test_host_claims.py`, from runs of
    /// heavy and gpu-lock.
    const SAMPLE: &str = include_str!("../tests/claims-sample.jsonl");

    /// Host's lines, as `areas/host/node/src/admission` writes them. A line
    /// written once is read for good: change these only by adding to them.
    #[test]
    fn what_host_writes_reads_back_unchanged() {
        let line = |event: &str| {
            format!(r#"{{"v":1,"boot_id":"b","claim":"c","at":5,"lost":0,"event":{event}}}"#)
        };
        let readings = r#""readings":{"host":{"pool_held":1,"pool_other":{"not_measured":"did not answer"},"wsl_available":2,"windows_available":3,"gpu_total":4,"gpu_free":5,"granted":1}}"#;
        for text in [
            line(
                r#""asked","by":"host","how":"run","pid":7,"program":"cargo","user":{"uid":1000,"name":null},"project_folder":"/w/p","session":{"not_measured":"none"},"within":null,"priority":null,"class":"can_wait","declared":{"wsl_memory":null,"windows_memory":null,"gpu":null},"applied":{"wsl_memory":1,"wsl_ceiling":2,"windows_memory":0,"gpu":"whole","all_cores":true},"settings":{"host":{"pool":1,"wsl_total":1,"wsl_floor":1,"windows_floor":1,"windows_ramp_ms":1,"all_core_jobs":2,"gpu_headroom":1,"front_after_ms":1,"repeated_within_ms":1}}"#,
            ),
            line(&format!(
                r#""waited","reason":"cores","numbers":{{"needed":3,"available":2}},{readings},"behind_another":true"#
            )),
            line(&format!(
                r#""waited","reason":"pool_silent","numbers":null,{readings}"#
            )),
            line(&format!(r#""granted","unit":"host-c.scope",{readings}"#)),
            line(
                r#""refused","why":"does_not_fit_alone","limit":"wsl_floor","numbers":{"needed":3,"available":2}"#,
            ),
            line(r#""refused","why":"asker_gone""#),
            line(
                r#""asked","by":"host","how":"run","pid":7,"program":"cargo","user":{"uid":1000,"name":null},"project_folder":"/w/p","session":{"not_measured":"none"},"within":null,"priority":null,"class":"agent","kind":"build:app","declared":{"wsl_memory":null,"wsl_ceiling":2,"windows_memory":null,"gpu":null},"applied":{"wsl_memory":1,"wsl_ceiling":2,"windows_memory":0,"gpu":null},"applied_from":{"wsl_memory":{"estimated":{"estimator":"most_and_a_quarter","version":1}},"wsl_ceiling":"declared","windows_memory":"default","gpu":"default"},"settings":{"host":{"pool":1,"wsl_total":1,"wsl_floor":1,"windows_floor":1,"windows_ramp_ms":1,"all_core_jobs":2,"gpu_headroom":1,"front_after_ms":1,"repeated_within_ms":1}}"#,
            ),
            line(&format!(
                r#""changed","from":{{"wsl_memory":1,"gpu":null}},"to":{{"wsl_memory":2,"gpu":{{"memory":3}}}},"waited_ms":4,{readings}"#
            )),
            line(r#""released","exit":0,"ended_by":"self""#),
            line(
                r#""released","exit":137,"ended_by":"self","measured":{"held":1,"touched":null,"swap_and_mapped":2,"hit_ceiling":true,"killed_for_memory":true}"#,
            ),
            line(r#""released","exit":null,"ended_by":"unknown""#),
        ] {
            let raw: serde_json::Value = serde_json::from_str(&text).unwrap();
            let line: ClaimLine =
                serde_json::from_str(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
            assert_eq!(serde_json::to_value(&line).unwrap(), raw);
        }
    }

    #[test]
    fn what_the_tools_write_reads_back_unchanged() {
        let mut events = std::collections::BTreeSet::new();
        for text in SAMPLE.lines() {
            let raw: serde_json::Value = serde_json::from_str(text).unwrap();
            let line: ClaimLine =
                serde_json::from_str(text).unwrap_or_else(|error| panic!("{error}: {text}"));
            assert_eq!(line.v, CLAIMS_VERSION);
            // Nothing the tools write is unknown to the types, or dropped.
            assert_eq!(serde_json::to_value(&line).unwrap(), raw);
            events.insert(raw["event"].as_str().unwrap().to_owned());
        }
        let all = ["asked", "granted", "refused", "released", "waited"];
        assert!(events.iter().eq(all), "the sample shows {events:?}");
    }
}
