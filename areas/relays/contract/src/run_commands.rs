//! The commands for driving a run and their shared answers.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    AgentSeat, DeskAsk, GateDecision, PublicEvent, Relay, ResumeMode, RunAttempts, RunEvidence,
    RunGate, RunInput, RunOutput, RunSendBack, RunSummary, RunTimeline, SeatConversation,
    UnreadRun,
};

/// List runs, optionally for one relay, and optionally only those that
/// were going at some time in a window.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunList {
    pub relay: Option<String>,
    /// The window's start, Unix ms: a run that ended before it is left
    /// out. A run still going is never left out by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u64>,
    /// The window's end, Unix ms, not included: a run started at or after
    /// it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
    /// At most this many, the newest first. Without it all, the oldest
    /// first; for a chat the 20 newest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// The next_cursor of the page before, with the same relay and window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
}

impl RunList {
    /// Every run whole, for an area that asks as part of another call: a
    /// chat's call would otherwise get a chat's page.
    pub fn every() -> RunList {
        RunList {
            full: Some(true),
            ..RunList::default()
        }
    }
}

/// Read why a run is waiting or stopped, the next command, its state and outputs.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunShow {
    pub run: String,
    #[serde(default)]
    pub events: bool,
    #[serde(default)]
    pub seats: bool,
    #[serde(default)]
    pub attempts: bool,
    #[serde(default)]
    pub evidence: bool,
    /// The run in time: each step's work, a gate's wait for you, the
    /// run's blocks until a resume, and the moments between.
    #[serde(default)]
    pub timeline: bool,
    #[serde(default)]
    pub relay: bool,
    /// Limit attempts and evidence to a step id.
    pub step: Option<String>,
    /// Every path the run folder changed at, not only the first ten.
    #[serde(default)]
    pub changed: bool,
}

/// Wait for a run to need its driver, end, or change.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunWait {
    pub run: String,
    #[serde(default)]
    pub until: WaitFor,
    /// Count events after this cursor from an earlier answer.
    pub since: Option<u64>,
    /// Seconds to wait at most. Default 3600.
    pub timeout: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum WaitFor {
    #[default]
    NeedsYou,
    Final,
    AnyChange,
}

macro_rules! decision {
    ($(#[$description:meta])* $name:ident $($field:ident: $type:ty),*) => {
        $(#[$description])*
        #[derive(Debug, Deserialize, Serialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            pub run: String,
            pub gate: String,
            /// The sequence from run show or run wait.
            pub seq: u64,
            $(pub $field: $type,)*
            pub reason: Option<String>,
            /// The id of the seat whose agent types the decision for the actor, as
            /// when the user answers in a seat's session.
            pub seat_id: Option<String>,
            /// Who acted: `user` for the user, otherwise an agent, as
            /// `agent:<name>` or a bare name; `agent:ahjo` when left out.
            pub actor: Option<String>,
        }
    };
}

decision!(/// Approve a pending user gate.
    RunApprove);
decision!(/// Reject a pending user gate.
    RunReject);
decision!(/// Pick an attempt at a pending user gate. Where several steps feed
    /// the gate, name the picked attempt's step too.
    RunPick attempt: i64, step: Option<String>);

/// Abort a run.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunAbort {
    pub run: String,
    pub reason: Option<String>,
    /// Who acted: `user` for the user, otherwise an agent, as `agent:<name>` or
    /// a bare name; `agent:ahjo` when left out.
    pub actor: Option<String>,
}

/// Resume a blocked run.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunResume {
    pub run: String,
    #[serde(default)]
    pub mode: ResumeMode,
    #[serde(default)]
    pub take_fail: bool,
    #[serde(default)]
    pub grant: bool,
    #[serde(default)]
    pub pick_best: bool,
    pub reason: Option<String>,
    /// Who acted: `user` for the user, otherwise an agent, as `agent:<name>` or
    /// a bare name; `agent:ahjo` when left out.
    pub actor: Option<String>,
}

/// Land a finished repository run.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunLand {
    pub run: String,
    #[serde(default)]
    pub force: bool,
}

/// Read what a seat's agent did in one attempt, from its harness's own
/// conversation: its words in order, each with the actions it took under
/// them (a tool and what it acted on), and the conversation's raw files.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunRead {
    pub run: String,
    pub step: String,
    /// The seat; the step's only seat when omitted.
    pub seat: Option<String>,
    /// The attempt; the seat's last when omitted.
    pub attempt: Option<i64>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunReadShown {
    pub node: String,
    pub conversation: SeatConversation,
}

/// Delete a finished run, its outputs and work it kept. Land a repository run first.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunDelete {
    pub run: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunsListed {
    pub node: String,
    pub runs: Vec<RunSummary>,
    /// The runs that could not be read, on every page and whatever relay or
    /// window was asked for: any may be going, with sessions of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<UnreadRun>,
    /// How many runs there are on every page together, without the unread.
    #[serde(default)]
    pub total: usize,
    /// There are more: pass this as cursor for the next ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// What this summary leaves out, and what gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortened: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunShown {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay: Option<Relay>,
    pub why: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_back: Option<RunSendBack>,
    pub next: Vec<String>,
    pub state: RunState,
    /// How many paths the run folder changed at under the attempt, while
    /// the run is blocked on that change.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub changed_count: usize,
    /// The first ten of them, relative to the folder; every one with
    /// `--changed`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_paths: Vec<String>,
    pub outputs: Vec<RunOutput>,
    pub asks: Vec<RunAsk>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gates: Vec<RunGate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<RunLogEvent>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seats: Option<Vec<AgentSeat>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempts: Option<RunAttempts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<RunEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeline: Option<RunTimeline>,
    /// Why `--timeline` found none: the rest of the answer stands.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub timeline_error: String,
    pub node: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunState {
    pub run_id: String,
    pub status: String,
    pub r#final: bool,
    pub resume_allowed: bool,
    pub epoch: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resume_policy: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub block_code: String,
    pub relay_slug: String,
    pub relay_id: String,
    pub relay_rev: i64,
    pub input_card_id: String,
    pub issue: String,
    pub cwd: String,
    pub repository: String,
    pub base: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub request_id: String,
    pub context_paths: Vec<String>,
    /// The earlier run whose step this run starts again, or empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rerun_of: String,
    pub inputs: Vec<RunInput>,
    /// The Desk asks a run that ended on Desk posted, with their addresses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desk_asks: Vec<DeskAsk>,
    pub event_count: usize,
    pub started_by: String,
    pub started_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ended_by: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunLogEvent {
    #[serde(flatten)]
    pub event: PublicEvent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunWaited {
    pub outcome: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_back: Option<RunSendBack>,
    pub cursor: u64,
    pub asks: Vec<RunAsk>,
    pub next: Vec<String>,
    pub outputs: Vec<RunResult>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunAsk {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    pub what: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub commands: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<GateDecision>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunResult {
    pub name: String,
    pub kind: String,
    pub value: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DecisionRecorded {
    pub node: String,
    pub run_id: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunChanged {
    pub node: String,
    pub run: RunState,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunLanded {
    pub node: String,
    pub landed: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunDeleted {
    pub node: String,
    pub deleted: String,
}

ahjo_core::typed_commands! {
    names NAMES;
    RunList => "run_list", RunsListed;
    RunShow => "run_show", RunShown;
    RunWait => "run_wait", RunWaited;
    RunApprove => "run_approve", DecisionRecorded;
    RunReject => "run_reject", DecisionRecorded;
    RunPick => "run_pick", DecisionRecorded;
    RunResume => "run_resume", RunChanged;
    RunAbort => "run_abort", RunChanged;
    RunLand => "run_land", RunLanded;
    RunDelete => "run_delete", RunDeleted;
    RunRead => "run_read", RunReadShown;
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}
