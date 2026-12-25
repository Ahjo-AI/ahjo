//! How heavy's and Host's jobs have fared: how many wait and run now, and
//! how many ended done, failed or stopped for memory over the last day and
//! week, with how long they waited. One read command, `heavy_show`, answers
//! it from Host's records: their claims (`claims.jsonl`, [`crate::claims`])
//! for the waits, and the meter's groups (`groups.jsonl`,
//! [`crate::record`]) for the jobs' runs and ends.
//!
//! It gives counts, times and durations only: never a job's program, its
//! arguments, its folder or the session that asked, so nothing of a
//! private workspace's can cross.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How far back the answer reaches: a week.
pub const HEAVY_BACK: u64 = 7 * 24 * 3_600_000;

/// Show how heavy jobs have fared on this machine: how many wait for
/// room and how many run now, and for the last 24 hours and the last 7
/// days how many ended done, failed, or stopped for memory, and the
/// longest wait; and the same for each hour of the week that had any,
/// for the numbers over time. Counts and durations only:
/// no job is named, so a private workspace's tells nothing more. Read
/// from Host's records (`claims.jsonl`, `groups.jsonl`).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HeavyShow {}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct HeavyShown {
    pub node: String,
    /// When the answer was read, Unix ms.
    pub now: u64,
    /// Jobs asking heavy or Host for room and not given it yet, whose asking
    /// process still runs.
    pub waiting: u32,
    /// Of those, how long the longest has waited so far, ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_longest_ms: Option<u64>,
    /// Heavy jobs running now: their scope has started and not ended.
    pub running: u32,
    /// The last 24 hours.
    pub day: HeavyTally,
    /// The last 7 days.
    pub week: HeavyTally,
    /// Each hour of the last 7 days in which a job ended or was given
    /// room, oldest first. Hours are UTC hours, so where the local zone
    /// is off the hour by a half (India, parts of Australia) a local day
    /// built from them is off by that half hour at each end.
    pub hours: Vec<HeavyHour>,
    /// When the claims begin, Unix ms, when that is less than 7 days
    /// ago: no wait before it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_from: Option<u64>,
    /// When the meter's groups begin, Unix ms, when that is less than 7
    /// days ago: no job's run or end before it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_from: Option<u64>,
    /// Why the records were not read, or not all of them, and how many of
    /// the week's ends could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_read: Option<String>,
}

/// How the jobs of a span fared.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct HeavyTally {
    pub done: u32,
    pub failed: u32,
    pub stopped_for_memory: u32,
    /// Jobs whose end the meter could not read: not counted as done.
    #[serde(default)]
    pub end_not_read: u32,
    /// The longest a job given room in the span had waited for it, ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longest_wait_ms: Option<u64>,
}

/// An hour's jobs.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct HeavyHour {
    /// The hour's start, Unix ms.
    pub hour: u64,
    /// The jobs that ended in it, and the longest wait of those given
    /// room in it.
    #[serde(flatten)]
    pub tally: HeavyTally,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HeavyEnd {
    /// Its work ended, or it was asked to stop.
    Done,
    /// systemd read its end as a failure, or its command, which Host started,
    /// exited with other than 0.
    Failed,
    /// The kernel's OOM killer or systemd-oomd killed a process in it.
    StoppedForMemory,
    /// The meter could not read how it ended.
    NotRead,
}

/// The records are read from where the last answer left off.
const HEAVY_WAIT: Duration = Duration::from_secs(30);

ahjo_core::typed_commands! {
    names NAMES;
    HeavyShow => "heavy_show", HeavyShown, timeout HEAVY_WAIT;
}
