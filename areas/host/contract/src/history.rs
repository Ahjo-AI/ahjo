//! Past jobs, one by one: what asked heavy, gpu-lock or Host for room, how long
//! it waited and why, what it held and how it ended. One read command,
//! `heavy_list`, answers it from Host's records: the claims
//! ([`crate::claims`]) joined to the meter's groups, their attribution and
//! their samples ([`crate::record`]).
//!
//! What the records do not hold is left out or said to be unmeasured,
//! never given as zero.

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::claims::{AskedHow, AskedOf, GpuNeed, Refusal, WaitReason};
use crate::record::Measured;

/// List past jobs that asked heavy, gpu-lock or Host for room, newest first: the
/// project, program and session that asked, how long each waited and why,
/// what it declared, what it held and touched, and how it ended. A
/// private workspace's job tells its times and sizes only. Read from
/// Host's records; a service that asks for no room is not listed.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HeavyList {
    /// How many days back from now, 1 to 31, by when the job asked.
    /// Defaults to 1.
    pub days: Option<u32>,
    /// Only one project's jobs, by its folder's name: `ahjo`.
    pub project: Option<String>,
    /// Only one session's jobs, by its name or its harness's own id.
    pub session: Option<String>,
    /// The most jobs listed, 1 to 500. Defaults to 50.
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct HeavyListed {
    pub node: String,
    /// The span asked about, Unix ms.
    pub from: u64,
    pub until: u64,
    /// The jobs that asked in it, newest first.
    pub jobs: Vec<PastJob>,
    /// How many more the span holds than `--limit` let through.
    pub left_out: u32,
    /// When the claims begin, Unix ms, when that is inside the span: no
    /// job before it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_from: Option<u64>,
    /// Why no job is named: the list of private workspaces, or the record
    /// of which folders jobs ran in, could not be read, so each tells its
    /// times and sizes only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unnamed: Option<String>,
    /// Which records could not be read, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_read: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct PastJob {
    /// The claim's id.
    pub claim: String,
    pub asked_of: AskedOf,
    pub how: AskedHow,
    /// The project folder's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Its project, program and session are not told: it ran in a private
    /// workspace, or cannot be told from one that did.
    pub withheld: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// The session's name, where the meter saw this job or another of the
    /// same session in the span run. None too, as `harness` and
    /// `harness_session` are, when the name holds a private workspace's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// The harness's own id for the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_session: Option<String>,
    /// The claim of the job it ran in or came from: a gpu-lock job runs
    /// through a heavy job, so one piece of work is two jobs here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<String>,
    /// Unix ms.
    pub asked_at: u64,
    /// From asking to the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_ms: Option<u64>,
    /// Each reason it waited for, in the order they first came. How long
    /// each lasted is not recorded.
    pub waited_for: Vec<WaitReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    /// None while it runs, and when it ended unseen (the meter was down).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<u64>,
    pub outcome: JobOutcome,
    /// Why it was refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refusal>,
    /// gpu-lock's and Host's jobs: heavy does not learn its jobs' exit
    /// codes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// Bytes it said it needs; none when it said nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_memory: Option<u64>,
    /// Bytes reserved for it, the last figure where its job changed it.
    /// heavy's are its ceiling too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_memory: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_windows_memory: Option<u64>,
    /// What it had of the graphics card, at the last. What it used of it is not
    /// measured per job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuNeed>,
    /// The most memory it was seen to hold that could not be dropped
    /// (anonymous, shared and kernel), in bytes. It held at least this: a
    /// peak shorter than the time between two reads can be missed, a fifth
    /// of a second, or two seconds in jobs from before the meter read them
    /// so often. For a gpu-lock job this and the next two are those of the
    /// heavy job it ran through.
    pub held_at_least: Measured<u64>,
    /// The most memory it reached, file cache included.
    pub touched: Measured<u64>,
    /// Processor time, in microseconds.
    pub cpu_usec: Measured<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobOutcome {
    /// No answer is recorded: it still waits, or its asker went away.
    NoAnswer,
    Refused,
    Running,
    /// gpu-lock's or Host's job exited with 0.
    Done,
    /// gpu-lock's or Host's job exited with another code, or systemd read a heavy
    /// job's end as a failure.
    Failed,
    /// A heavy job's end. Whether its command succeeded is not recorded.
    Ended,
    /// The kernel's OOM killer or systemd-oomd killed a process in it.
    StoppedForMemory,
    /// It was given room, and how it ended is not recorded or could not be
    /// read: a gpu-lock job may still run, and a slot for a Windows
    /// launcher has no end the records see.
    NoEnd,
}

/// The samples of the listed jobs' days are read, compressed ones too.
const HISTORY_WAIT: Duration = Duration::from_secs(50);

ahjo_core::typed_commands! {
    names NAMES;
    HeavyList => "heavy_list", HeavyListed, timeout HISTORY_WAIT;
}
