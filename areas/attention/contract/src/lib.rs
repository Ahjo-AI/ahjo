//! The attention area's wire types: one read of what needs attention across the
//! node's sessions, relay runs, scheduled prompts, issues and the Desk's open
//! asks, worked out from the owning areas when it is asked.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What needs attention across sessions, relay runs, scheduled prompts, issues and the Desk's open asks, in one short read: call it for "what needs my attention" or "what changed since I last looked" (since).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttentionShow {
    /// Only what changed after this RFC 3339 time, such as an earlier at, or has no time. Counts stay whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
    /// Lines per list, to 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AttentionShown {
    pub node: String,
    /// When this was worked out: give it as since to see only what changed after.
    pub at: String,
    /// Sessions waiting for an answer or with a report nobody has seen, runs blocked or failed, and scheduled prompts held or whose last send failed.
    pub attention: Lines,
    /// What waits for the user on the Desk, questions before notices of how work came out. ask_show gives one. Absent where the connectors have no Desk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<Lines>,
    pub sessions: AttentionSessions,
    pub runs: AttentionRuns,
    pub scheduled: AttentionScheduled,
    pub issues: AttentionIssues,
    /// The parts that could not be read, and why: their area is off, failed or did not answer in time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unavailable: Vec<Unavailable>,
    /// What this summary leaves out, and what gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortened: Option<String>,
}

/// Some of the lines of one kind, with how many more there were.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct Lines {
    pub lines: Vec<AttentionLine>,
    /// How many more there were than are shown.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub left_out: usize,
}

/// One thing, by the reference its own command takes.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct AttentionLine {
    /// What its command takes: a session's id, a run's id, a scheduled prompt's id, an issue's id or an ask's id.
    #[serde(rename = "ref")]
    pub reference: String,
    /// What a person calls it: the session's or scheduled prompt's name, the relay and run number, the issue's title.
    pub name: String,
    /// Why it is here, or its state.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// When it last changed (RFC 3339), when that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The command that shows it, from which the commands that act on it follow. A summary gives it under attention alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct AttentionSessions {
    /// Sessions in all.
    pub total: usize,
    pub working: usize,
    pub needs_input: usize,
    pub idle: usize,
    /// Sessions whose agent is working now.
    pub agents_working: Lines,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct AttentionRuns {
    pub running: Lines,
    /// Blocked.
    pub waiting: Lines,
    /// Ended in the last day, or since.
    pub ended: Lines,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct AttentionScheduled {
    /// Prompts that will send, soonest first.
    pub active: Lines,
    pub paused: usize,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct AttentionIssues {
    /// Each project with items not closed, busiest first.
    pub projects: Vec<ProjectCounts>,
    /// How many more projects there were than are shown.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub projects_left_out: usize,
    /// Items in progress, by priority, with who has them where that is known.
    pub in_progress: Lines,
    /// Items that need a look, by priority: nothing moves them and nothing they wait on is named. issue_list says it of every item.
    #[serde(default)]
    pub look: Lines,
}

/// How many items in one project are not closed, in progress and blocked.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct ProjectCounts {
    /// As issue_list names it.
    pub project: String,
    pub open: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub in_progress: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub blocked: usize,
    /// Why the project's last read failed: its counts are then from the read before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A part that could not be read.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct Unavailable {
    /// sessions, runs, scheduled, issues or asks.
    pub part: String,
    /// The command that was run for it.
    pub command: String,
    /// The error's code: area_off when its area is turned off, area_closed when its area could not open its stored data, timeout when it did not answer in time, unlisted when a tmux server could not be listed and its sessions are told as they were, unread when some of the node's runs could not be read and are not told, earlier when a project is still being read and its issues are told as last read.
    pub code: String,
    pub message: String,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

ahjo_core::typed_commands! {
    names NAMES;
    AttentionShow => "attention_show", AttentionShown;
}
