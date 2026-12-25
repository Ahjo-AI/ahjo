//! What Host's meter records about the machine, one JSON object a line,
//! in the folder `[host] records` names (`/srv/data/host` on the user's
//! machine). These types are the record's definition: the node writes them
//! and every reader (the Machine page, `ahjo host`, the measurement check,
//! replay) parses them.
//!
//! The records are measurements only: what the kernel, systemd and Windows
//! reported, as read, never changed afterwards. Estimates are derived from
//! them elsewhere and decisions are recorded elsewhere. No record holds a
//! command's arguments, its environment, a note or a purpose text.
//!
//! | File | One line |
//! |---|---|
//! | `groups.jsonl` | the meter starting ([`MeterStarted`]), a group appearing ([`GroupAppeared`]) or ending ([`GroupEnded`]) |
//! | `attribution.jsonl` | who a group belongs to, read once soon after it appears ([`GroupAttribution`]) |
//! | `series/<day>.jsonl` | one group's counters at one moment ([`GroupSample`]) |
//! | `machine/<day>.jsonl` | the machine each minute ([`MachineSample`]) |
//! | `hours.jsonl` | one hour of the lines above, summed up as the hour ends ([`HourLoad`]) |
//!
//! `claims.jsonl` in the same folder is not the meter's: what heavy,
//! gpu-lock and Host were asked and answered ([`crate::claims`]).
//!
//! `hours.jsonl` alone is not a measurement: it is worked out from the
//! lines above, so a reader of the machine's load over days never reads the
//! series. It is kept at its own [`HOURS_VERSION`]; a line at another
//! version is worked out again from the lines it came from, and the file
//! may be removed to rebuild it whole.
//!
//! A day is a UTC date, `2026-12-11`. A day that has ended is compressed to
//! `<day>.jsonl.gz`. Times are Unix milliseconds; sizes are bytes; CPU and
//! pressure are cumulative microseconds since the counter began, so a
//! reader takes differences between two samples of the same group.
//!
//! A **group** is a cgroup under the user slices: a job's scope, a
//! service's unit, an agent pane's scope. Its id is
//! `<node>:<boot_id>:<inode>`, which no other group shares: a path is
//! reused (a service restarted), an inode within one boot is not. Every line carries `v`, the
//! [`RECORD_VERSION`] it was written at.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The version of the record's shape. It changes when a field is renamed
/// or its meaning changes; an added optional field leaves it as it is.
pub const RECORD_VERSION: u32 = 1;

/// The version of `hours.jsonl`'s lines ([`HourLoad`]). It changes when a
/// field or how an hour is worked out changes; lines at another version
/// are worked out again from the records.
///
/// 2: a heavy job under a private workspace is told as one, never by
/// its folder's name. 3: what no group holds is named `system`.
pub const HOURS_VERSION: u32 = 3;

/// A value as read, or why it could not be read. Nothing unmeasured is
/// written as zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Measured<T> {
    Value(T),
    NotMeasured { not_measured: String },
}

impl<T> Measured<T> {
    pub fn not(reason: impl Into<String>) -> Measured<T> {
        Measured::NotMeasured {
            not_measured: reason.into(),
        }
    }

    pub fn value(&self) -> Option<&T> {
        match self {
            Measured::Value(value) => Some(value),
            Measured::NotMeasured { .. } => None,
        }
    }
}

impl<T> From<Result<T, String>> for Measured<T> {
    fn from(read: Result<T, String>) -> Measured<T> {
        read.map_or_else(Measured::not, Measured::Value)
    }
}

/// How often a group is sampled: a job every two seconds while it runs,
/// everything else (services, agent panes, the user's programs) each
/// minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SampleCadence {
    Job,
    Minute,
}

/// How the meter learned of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FoundBy {
    /// The kernel said it was made, while the meter ran.
    Event,
    /// It was there when the meter started: it began during a gap, or
    /// before the records did.
    Start,
}

/// A line of `groups.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum GroupEvent {
    Started(MeterStarted),
    Appeared(GroupAppeared),
    Ended(GroupEnded),
}

/// The meter started (the node started). Nothing between `gap_from` and
/// `at` was measured, and a gap is never filled in. Groups alive at both
/// ends of the gap keep their id and get no new `appeared` line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MeterStarted {
    pub v: u32,
    pub at: u64,
    /// The node, by its stable id.
    pub node: String,
    /// The node's build.
    pub build: String,
    pub boot_id: String,
    /// The last moment the records hold before this start; `None` when
    /// they hold nothing.
    pub gap_from: Option<u64>,
    /// The groups open before the gap and alive after it. With the lines
    /// after this one, they say which groups are open, so a start reads
    /// the records back only to the start before it.
    pub continuing: Vec<OpenGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OpenGroup {
    pub group: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupAppeared {
    pub v: u32,
    pub group: String,
    pub at: u64,
    /// Below `/sys/fs/cgroup`: `user.slice/user-1000.slice/…/heavy-….scope`.
    pub path: String,
    /// The systemd unit, the path's last part.
    pub unit: String,
    /// The user whose slice holds it; `None` outside the user slices.
    pub uid: Option<u32>,
    pub cadence: SampleCadence,
    pub found: FoundBy,
}

/// A group is gone. Its cgroup is removed when it ends, so nothing is read
/// from it then: its counters are known up to `last_sample_at`, and those
/// only rise, so each is a lower bound on the group's total. What systemd
/// read as it ended comes from the journal, in `ending`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupEnded {
    pub v: u32,
    pub group: String,
    /// When the meter saw it go; `None` when it went while the meter was
    /// not running (between `gap_from` and `at` of the next start).
    pub at: Option<u64>,
    /// When the meter noticed: `at`, or the next start.
    pub noticed_at: u64,
    pub last_sample_at: Option<u64>,
    /// A job's [`GroupSample::held_peak`] as it ended: what it held after
    /// its last sample is here only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_peak: Option<u64>,
    pub ending: Measured<GroupEnding>,
}

/// What the user journal says about a unit's end, read once, a few seconds
/// after it ended.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupEnding {
    /// systemd's result: `success`, `oom-kill`, `exit-code`, `signal`, …;
    /// `None` when the journal holds no line on it. A scope that ends
    /// cleanly having used little says nothing (systemd logs its
    /// resources line below info, and a failure always above), so
    /// readers take `None` with no kills as a clean end. A journal that
    /// could not be read leaves the whole ending not measured.
    pub result: Option<String>,
    /// systemd stopped it because it was asked to (`systemctl stop`, a
    /// restart, an upgrade), rather than its work ending.
    pub stopped: bool,
    /// Times systemd said the kernel's OOM killer killed a process in it.
    pub kernel_oom_kills: u32,
    /// Processes systemd-oomd killed in it, for the pressure of a slice
    /// above it.
    pub oomd_killed: Option<u32>,
    /// The cgroup whose memory ceiling the kernel's OOM killer acted on,
    /// from the kernel's own line, when the journal kept it: the group's
    /// own (its ceiling) or a slice above it (a shared pool).
    pub oom_memcg: Option<String>,
    /// CPU time over its whole life, as systemd read it at the end: exact,
    /// not a lower bound.
    pub cpu_usec: Option<u64>,
    /// `memory.peak` at the end, when systemd printed it. It counts file
    /// cache, so it says how close the group came to its ceiling, not what
    /// its work needed.
    pub memory_peak: Option<u64>,
    pub swap_peak: Option<u64>,
}

/// One group's counters, read from its cgroup at `t`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupSample {
    pub v: u32,
    pub group: String,
    pub t: u64,
    /// `memory.current`.
    pub current: Measured<u64>,
    /// `memory.peak`: the most it has held since it began, page cache
    /// included, so it climbs toward the ceiling whatever the job needs
    /// (a job's need is anonymous plus shared memory). Kept raw: the last
    /// sample before an end, which the kernel's removal of the group leaves
    /// unread, already holds the most it reached until then.
    pub memory_peak: Measured<u64>,
    /// From `memory.stat`: anonymous memory, shared memory, kernel
    /// memory, page cache and the part of it mapped into processes.
    pub anon: Measured<u64>,
    pub shmem: Measured<u64>,
    pub kernel: Measured<u64>,
    pub file: Measured<u64>,
    pub file_mapped: Measured<u64>,
    /// A job's most anonymous, shared and kernel memory at one moment since
    /// this meter began to read it, in bytes: read several times between
    /// samples, since a build's peaks are shorter than the time between
    /// two. Not there for a group read each minute, for a job's sample
    /// beside its attribution, and in records from before it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_peak: Option<u64>,
    /// `memory.swap.current`.
    pub swap: Measured<u64>,
    /// `memory.swap.peak`.
    pub swap_peak: Measured<u64>,
    /// `memory.max`; `null` when it has none of its own (a slice above it
    /// may still cap it).
    pub ceiling: Measured<Option<u64>>,
    /// `memory.events` `max`: times it reached its ceiling.
    pub ceiling_hits: Measured<u64>,
    /// `memory.events` `oom_kill`.
    pub oom_kills: Measured<u64>,
    /// `memory.stat` `workingset_refault_file`: page cache read back after
    /// it was reclaimed.
    pub refaults_file: Measured<u64>,
    /// `memory.stat` `pgmajfault`.
    pub major_faults: Measured<u64>,
    /// `memory.pressure` and `io.pressure` totals.
    pub mem_pressure_some_us: Measured<u64>,
    pub mem_pressure_full_us: Measured<u64>,
    pub io_pressure_some_us: Measured<u64>,
    /// `cpu.stat` `usage_usec`.
    pub cpu_usec: Measured<u64>,
    /// `pids.current`.
    pub pids: Measured<u64>,
}

impl GroupSample {
    /// What it held at `t` that could not be dropped: anonymous, shared and
    /// kernel memory, where all three were measured.
    pub fn held(&self) -> Option<u64> {
        Some(self.anon.value()? + self.shmem.value()? + self.kernel.value()?)
    }
}

/// What a record holds in place of the folder of a process in a private
/// workspace, or in one that could not be told not to be: no path.
pub const PRIVATE_FOLDER: &str = "private workspace";

/// Who a group belongs to, from the files of the tool that gave it room
/// (Host's ledger, or heavy's and gpu-lock's while they still admit work)
/// and the group's process. Read once, a second after the group appears.
/// Only these fields are read from the process: never its arguments or the
/// rest of its environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupAttribution {
    pub v: u32,
    pub group: String,
    pub at: u64,
    /// The process read: the job's own (heavy's record names it), else the
    /// group's first.
    pub pid: Measured<u32>,
    /// The executable's file name only: `cargo`, `python3.12`.
    pub program: Measured<String>,
    pub user: Measured<UserRef>,
    /// The project folder the process works in: the nearest folder above
    /// its working folder that holds a Beads store. In a private workspace,
    /// and in any folder while the private list does not read, it is
    /// [`PRIVATE_FOLDER`], and nothing is looked at. Lines written before
    /// 2026-12-25 may hold a private path, so it is read only through the
    /// meter's `Privacy`, which names no private folder.
    pub project_folder: Measured<String>,
    /// The session whose environment the process carries: the one it was
    /// started from. A daemon a session's command started (a build cache,
    /// a language server) carries that session even under a service.
    pub session: Measured<SessionRef>,
    /// heavy's or Host's reservation, when it admitted the group. The unit
    /// tells which: heavy's is `heavy-<token>.scope`, Host's
    /// `host-<claim>.scope`, which names its claim in `claims.jsonl`.
    pub heavy: Option<HeavyReservation>,
    /// gpu-lock's claim, when gpu-lock admitted the group's process, or what
    /// Host gave its job of the graphics card; null when neither did. Lines
    /// written before 2026-12-13 say null for every group: the meter misread
    /// gpu-lock's file, so there null says nothing.
    pub gpu: Measured<Option<GpuClaim>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UserRef {
    pub uid: u32,
    pub name: Option<String>,
}

/// The agent session the process runs in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionRef {
    /// The tmux session's name and id (`$42`). The id is reused after
    /// the tmux server restarts; `key` is not.
    pub name: String,
    pub tmux_id: String,
    pub harness: Option<String>,
    /// The harness's own id for the conversation, when its environment
    /// carries one (`CLAUDE_CODE_SESSION_ID`, `CODEX_THREAD_ID`).
    pub key: Option<String>,
}

/// What heavy or Host reserved for the group. heavy writes the reservation
/// it applied: a job that declared nothing shows the whole pool here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HeavyReservation {
    pub memory: u64,
    pub windows_memory: u64,
    pub since: u64,
}

/// What gpu-lock granted the group's process, or Host its job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GpuClaim {
    /// The graphics card memory it was budgeted; 0 means the whole card.
    pub budget: u64,
    pub lane: Option<String>,
    pub priority: Option<i64>,
    pub admitted: Option<u64>,
}

/// The machine at `t`, each minute.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MachineSample {
    pub v: u32,
    pub t: u64,
    pub wsl: Measured<LinuxMemory>,
    pub cpu: Measured<CpuCounters>,
    pub pressure: Measured<MachinePressure>,
    pub windows: Measured<WindowsMemory>,
    pub gpu: Measured<Vec<GpuSample>>,
    /// Each slice by its path below `/sys/fs/cgroup`: the user slices,
    /// each user's manager and the slices in it, and `system.slice`.
    pub slices: BTreeMap<String, Measured<SliceSample>>,
    pub disks: Vec<DiskSample>,
}

/// `/proc/meminfo` on the Linux side (inside WSL on this machine).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LinuxMemory {
    pub total: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    /// `MemFree`: memory holding nothing. `None` in lines written before
    /// it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free: Option<u64>,
    /// The page cache of files: `Cached` and `Buffers` less `Shmem`
    /// (shared memory is counted there but cannot be dropped). `None` in
    /// lines written before it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_cache: Option<u64>,
}

impl LinuxMemory {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }

    /// The file cache the machine gives back when it needs the room,
    /// within what is not used: no more than `MemAvailable` less
    /// `MemFree`. The kernel holds back part of the cache from what it
    /// says is available (its low watermarks, pages it cannot drop), so
    /// where the cache reads larger than that, it is clamped. Drawn on
    /// top of the used memory, the layer is then a little less than the
    /// real cache, never more, and never reaches into what is used.
    pub fn file_cache_given_back(&self) -> Option<u64> {
        let room = self.available.saturating_sub(self.free?);
        Some(self.file_cache?.min(room))
    }
}

/// `/proc/stat`'s first line, all CPUs together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CpuCounters {
    pub busy_usec: u64,
    pub total_usec: u64,
}

/// `/proc/pressure` totals for the whole machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MachinePressure {
    pub memory_some_us: u64,
    pub memory_full_us: u64,
    pub io_some_us: u64,
    pub io_full_us: u64,
    pub cpu_some_us: u64,
}

/// Windows' memory as Windows reports it, with the WSL VM's working set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WindowsMemory {
    pub total: u64,
    pub available: u64,
    /// Committed memory, and the most that may be committed.
    pub committed: u64,
    pub commit_limit: u64,
    /// `vmmemWSL`'s working set: what Windows has given the WSL VM.
    pub vm_working_set: u64,
}

impl WindowsMemory {
    /// Windows' memory in use, the WSL VM's included. Derived, so not stored.
    pub fn usage(&self) -> crate::Usage {
        crate::Usage {
            used: self.total.saturating_sub(self.available),
            total: self.total,
        }
    }

    /// The part of [`WindowsMemory::usage`] held for WSL, if it can be told
    /// from the rest: not when Windows named no VM, or one larger than all
    /// that is used. Derived, so not stored.
    pub fn held_for_linux(&self) -> Option<u64> {
        let held = self.vm_working_set;
        (held > 0 && held <= self.usage().used).then_some(held)
    }

    /// What Windows' own programs (Unreal, the browser) use: Windows'
    /// used memory less what it has given WSL. Derived, so not stored.
    pub fn programs(&self) -> u64 {
        self.total
            .saturating_sub(self.available)
            .saturating_sub(self.vm_working_set)
    }

    /// Memory WSL holds and does not use: the VM's working set less what
    /// WSL uses. Derived, so not stored.
    pub fn wsl_unreturned(&self, wsl: &LinuxMemory) -> u64 {
        self.vm_working_set.saturating_sub(wsl.used())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GpuSample {
    pub name: String,
    pub used: Option<u64>,
    pub total: Option<u64>,
    /// Utilisation in percent.
    pub util: Option<f32>,
}

/// A slice's totals: everything in it together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SliceSample {
    pub current: Measured<u64>,
    pub anon: Measured<u64>,
    pub file: Measured<u64>,
    pub swap: Measured<u64>,
    pub ceiling: Measured<Option<u64>>,
    /// `memory.events` `oom_kill`, which counts the slice's groups too,
    /// ended ones included: a kill in a job's last moments, after its last
    /// sample, still shows here.
    pub oom_kills: Measured<u64>,
    pub mem_pressure_some_us: Measured<u64>,
    pub mem_pressure_full_us: Measured<u64>,
    pub cpu_usec: Measured<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiskSample {
    pub name: String,
    pub used: u64,
    pub total: u64,
}

/// Who used the machine, as the load is told: the five groups every
/// part of the processor and Linux memory falls in.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LoadGroup {
    /// The agents' own work: a group whose process carries an agent
    /// session's harness, or one in `agents.slice`.
    AgentHarnesses,
    /// The decision desks (`desk@<name>` units).
    Desks,
    /// What heavy or Host admitted: a group in either's slice.
    HeavyJobs,
    /// Every other measured group: services, the user's programs, logins.
    Services,
    /// What no measured group holds: the system's own services and the
    /// kernel. The machine's memory in use is its total less what it has
    /// available, so the page cache the kernel can take back is in no
    /// group, this one included.
    System,
}

impl LoadGroup {
    pub const ALL: [LoadGroup; 5] = [
        LoadGroup::AgentHarnesses,
        LoadGroup::Desks,
        LoadGroup::HeavyJobs,
        LoadGroup::Services,
        LoadGroup::System,
    ];
}

/// One user's part of an hour: a harness, a desk, a heavy job's project,
/// a service. Names are unit, harness and project folder names only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LoadUse {
    pub group: LoadGroup,
    pub name: String,
    /// Its processor time, as a share of the whole machine's over the
    /// span, in percent: 100 is every thread busy throughout.
    pub processor: f32,
    /// Its Linux memory (anonymous, shared and kernel memory; page cache
    /// is not its own), the average of what it held each minute, bytes.
    pub memory: u64,
}

/// One hour of the machine, from `hour` (Unix ms, on the hour, UTC) to
/// the next, worked out from the machine's minute lines and the groups'
/// samples. A figure no minute measured is `None`. Each minute's groups
/// are summed first and the hour is the average of those sums, so a short
/// job counts for the minutes it ran, and the groups together never hold
/// more than the machine said it used that minute.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HourLoad {
    pub v: u32,
    pub hour: u64,
    /// The machine lines it was worked out from: 60 for a whole hour, fewer
    /// when the node was down for part of it.
    pub minutes: u32,
    /// The processor: the busiest minute, and the hour's average, in
    /// percent of every thread.
    pub processor_peak: Option<f32>,
    pub processor: Option<f32>,
    /// Linux memory in use (total less available): the most of any minute,
    /// the average, and the total then, bytes.
    pub linux_peak: Option<u64>,
    pub linux: Option<u64>,
    pub linux_total: Option<u64>,
    /// The Linux file cache the machine gives back when it needs the
    /// room, the hour's average, bytes ([`LinuxMemory::file_cache_given_back`]):
    /// not in use, and not in `linux`. `None` for an hour summed before
    /// it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_file_cache: Option<u64>,
    /// Windows memory in use (the WSL VM's included), as Linux's.
    pub windows_peak: Option<u64>,
    pub windows: Option<u64>,
    pub windows_total: Option<u64>,
    /// The graphics card's busiest minute and average, percent.
    pub graphics_peak: Option<f32>,
    pub graphics: Option<f32>,
    /// The minute with the most waiting: the share of it in which some
    /// work stood waiting for memory or for the disk (pressure), percent.
    pub waiting_peak: Option<f32>,
    /// Processes the kernel's OOM killer killed, in the user's and the
    /// system's slices.
    pub oom_kills: u32,
    /// Who used it, heaviest first in each group; [`LoadGroup::System`]
    /// holds what no group did.
    pub uses: Vec<LoadUse>,
}

/// One minute of an hour, read from the records when an hour is opened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MinuteLoad {
    /// The machine line's time, Unix ms.
    pub t: u64,
    pub processor: Option<f32>,
    pub linux: Option<u64>,
    /// As [`HourLoad::linux_file_cache`], that minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_file_cache: Option<u64>,
    pub windows: Option<u64>,
    pub graphics: Option<f32>,
    pub waiting: Option<f32>,
    pub oom_kills: u32,
    /// Each group's part that minute, in [`LoadGroup::ALL`]'s order.
    pub processor_by: [f32; 5],
    pub memory_by: [u64; 5],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unmeasured_value_says_why_and_a_measured_one_is_the_number() {
        let read: Measured<u64> = Measured::Value(7);
        let not: Measured<u64> = Measured::not("the group ended");
        assert_eq!(serde_json::to_string(&read).unwrap(), "7");
        assert_eq!(
            serde_json::to_string(&not).unwrap(),
            r#"{"not_measured":"the group ended"}"#
        );
        let back: Measured<u64> = serde_json::from_str(r#"{"not_measured":"x"}"#).unwrap();
        assert_eq!(back, Measured::not("x"));
        let unlimited: Measured<Option<u64>> = serde_json::from_str("null").unwrap();
        assert_eq!(unlimited, Measured::Value(None));
    }

    #[test]
    fn a_groups_line_names_its_event() {
        let line = GroupEvent::Ended(GroupEnded {
            v: RECORD_VERSION,
            group: "b:1".into(),
            at: None,
            noticed_at: 5,
            last_sample_at: Some(3),
            held_peak: None,
            ending: Measured::not("another user's journal"),
        });
        let json = serde_json::to_value(&line).unwrap();
        assert_eq!(json["event"], "ended");
        assert_eq!(
            serde_json::from_value::<GroupEvent>(json).unwrap(),
            line,
            "a reader parses what the meter writes"
        );
    }

    #[test]
    fn windows_programs_and_unreturned_memory_come_from_the_raw_figures() {
        // E7 on 2026-12-10, and the reading of 2026-12-11.
        let gib = 1 << 30;
        let windows = WindowsMemory {
            total: 64 * gib,
            available: 14 * gib,
            committed: 0,
            commit_limit: 0,
            vm_working_set: 25 * gib,
        };
        let wsl = LinuxMemory {
            total: 32 * gib,
            available: 26 * gib,
            swap_total: 0,
            swap_free: 0,
            free: None,
            file_cache: None,
        };
        assert_eq!(windows.programs(), 25 * gib);
        // The parts of the live dial: the two are all that is used, or it
        // is not told in parts.
        assert_eq!(windows.held_for_linux(), Some(25 * gib));
        assert_eq!(windows.usage().used, 50 * gib);
        for vm_working_set in [0, 51 * gib] {
            let unknown = WindowsMemory {
                vm_working_set,
                ..windows
            };
            assert_eq!(unknown.held_for_linux(), None);
        }
        assert_eq!(windows.wsl_unreturned(&wsl), 19 * gib);
    }
}
