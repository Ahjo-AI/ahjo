//! Request and response types for the scheduled commands.

use ahjo_core::NodeId;
use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Schedule, ScheduledPrompt, SendEntry};

/// List the scheduled prompts and when they send.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledList {
    /// Each prompt in full, as `scheduled show` gives it, instead of its summary.
    pub full: Option<bool>,
    /// What the caller reads beyond the first scheduled prompt: changed_sends. Without it, a prompt with moved sends comes without them, held with "update Ahjo", and is not changed. The command line and MCP read them always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Vec<String>>,
}

/// Show a scheduled prompt in full, with its recent sends and audit.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledShow {
    /// The scheduled prompt’s id, or its name if unique.
    pub id: String,
    /// What the caller reads beyond the first scheduled prompt: changed_sends. Without it, a prompt with moved sends comes without them, held with "update Ahjo", and is not changed. The command line and MCP read them always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Vec<String>>,
}

/// Schedule a prompt into sessions, every N minutes, on a cron or once.
///
/// Example: ahjo scheduled create nudge 'Check the build' ops build --every 60
/// Example: ahjo scheduled create review 'Review the night' ops --at 2026-12-04T09:00 --timezone Europe/Helsinki
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledCreate {
    /// The name of the scheduled prompt.
    pub name: String,
    /// Pasted into each session, then Enter.
    pub prompt: String,
    /// Session names, user/name for another Unix user's. On the command line, give each after the prompt.
    pub sessions: Vec<String>,
    /// Fire every this many minutes.
    #[schemars(range(min = 1))]
    pub every: Option<i64>,
    /// Five cron fields, instead of every.
    pub cron: Option<String>,
    /// Send once, at this time instead of every or cron: 2026-12-04T09:00 in the timezone, or an instant with its offset.
    pub at: Option<String>,
    /// IANA zone for cron and at. Defaults to the node's zone.
    pub timezone: Option<String>,
    /// Start paused. Defaults to false.
    pub paused: Option<bool>,
    /// Who the prompt's audit names for this change: user, or agent:<name>. Defaults to agent:ahjo.
    pub by: Option<String>,
    /// The issue (a Bead) the prompt is about, named last in the line Ahjo puts first in a prompt an agent schedules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}

/// Change the given fields of a scheduled prompt.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledEdit {
    /// The scheduled prompt’s id, or its name if unique.
    pub id: String,
    /// The new name of the scheduled prompt.
    pub name: Option<String>,
    /// Pasted into each session, then Enter.
    pub prompt: Option<String>,
    /// Replacement session names, user/name for another Unix user's. Repeat --sessions for each.
    pub sessions: Option<Vec<String>>,
    /// Fire every this many minutes.
    #[schemars(range(min = 1))]
    pub every: Option<i64>,
    /// Five cron fields, instead of every.
    pub cron: Option<String>,
    /// Send once, at this time instead of every or cron: 2026-12-04T09:00 in the timezone, or an instant with its offset.
    pub at: Option<String>,
    /// IANA zone for cron and at. Defaults to the node's zone.
    pub timezone: Option<String>,
    /// Who the prompt's audit names for this change: user, or agent:<name>. Defaults to agent:ahjo.
    pub by: Option<String>,
    /// The prompt's updated_at as the caller saw it; refused if it has changed since. Without it, the edit applies to the prompt as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<Timestamp>,
    /// What the caller reads beyond the first scheduled prompt: changed_sends. Without it, a prompt with moved sends comes without them, held with "update Ahjo", and is not changed. The command line and MCP read them always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Vec<String>>,
}

/// Duplicate a scheduled prompt and start the copy paused.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledCopy {
    /// The scheduled prompt’s id, or its name if unique.
    pub id: String,
    /// The copy's name. Defaults to the original name with (copy) appended.
    pub name: Option<String>,
    /// Who the prompt's audit names for this change: user, or agent:<name>. Defaults to agent:ahjo.
    pub by: Option<String>,
}

/// Pause a scheduled prompt.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledPause {
    /// The scheduled prompt’s id, or its name if unique.
    pub id: String,
    /// Who the prompt's audit names for this change: user, or agent:<name>. Defaults to agent:ahjo.
    pub by: Option<String>,
    /// What the caller reads beyond the first scheduled prompt: changed_sends. Without it, a prompt with moved sends comes without them, held with "update Ahjo", and is not changed. The command line and MCP read them always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Vec<String>>,
}

/// Resume a paused or held scheduled prompt.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledResume {
    /// The scheduled prompt’s id, or its name if unique.
    pub id: String,
    /// Who the prompt's audit names for this change: user, or agent:<name>. Defaults to agent:ahjo.
    pub by: Option<String>,
    /// What the caller reads beyond the first scheduled prompt: changed_sends. Without it, a prompt with moved sends comes without them, held with "update Ahjo", and is not changed. The command line and MCP read them always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Vec<String>>,
}

/// Send a scheduled prompt now, whatever its schedule.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledSend {
    /// The scheduled prompt’s id, or its name if unique.
    pub id: String,
    /// Who the prompt's audit names for this change: user, or agent:<name>. Defaults to agent:ahjo.
    pub by: Option<String>,
    /// What the caller reads beyond the first scheduled prompt: changed_sends. Without it, a prompt with moved sends comes without them, held with "update Ahjo", and is not changed. The command line and MCP read them always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Vec<String>>,
}

/// Delete a scheduled prompt.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledDelete {
    /// The scheduled prompt’s id, or its name if unique.
    pub id: String,
}

/// What this node's scheduled prompts can do now: whether one send can
/// be moved, and what a caller may say it reads.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledCapabilities {}

/// Move one send of a scheduled prompt to another time; its other sends
/// keep theirs. Refused unless the node moves sends ([`ScheduledCapable`])
/// and the prompt still stands as the caller saw it.
///
/// Example: ahjo scheduled move-send nudge --nominal 2026-12-14T08:00:00Z --effective 2026-12-14T08:00:00Z --updated-at 2026-12-10T09:12:00Z --to 2026-12-14T13:00:00Z
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledMoveSend {
    /// The scheduled prompt’s id, or its name if unique.
    pub id: String,
    /// The send's own time, as its schedule gives it: which send.
    pub nominal: Timestamp,
    /// When the send goes now, as the caller saw it: its own time, or where it was moved.
    pub effective: Timestamp,
    /// The prompt's updated_at as the caller saw it; refused if it has changed since.
    pub updated_at: Timestamp,
    /// When it goes instead; its own time puts it back.
    pub to: Timestamp,
    /// Who the prompt's audit names for this change: user, or agent:<name>. Defaults to agent:ahjo.
    pub by: Option<String>,
}

/// Find the session one send went to, as it stands now: the one holding
/// the pane the prompt was pasted into, whatever it is named since.
/// Refused when that pane has closed or its tmux server has restarted,
/// never answered with another session that has the name.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledShowSession {
    /// The scheduled prompt’s id, or its name if unique.
    pub id: String,
    /// The send's id, from the prompt's `recent_sends`.
    pub send: String,
    /// Which of the send's sessions, as it was named then: `name`, or `user/name`.
    pub session: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ScheduledSessionShown {
    #[schemars(with = "String")]
    pub node: NodeId,
    /// The session's id, as `session list` gives it.
    pub session: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ScheduledCapable {
    #[schemars(with = "String")]
    pub node: NodeId,
    /// Whether a single send can be moved here now ([`ScheduledMoveSend`]).
    pub moves: bool,
    /// What a caller may name in `reads`.
    pub reads: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ScheduledListed {
    #[schemars(with = "String")]
    pub node: NodeId,
    /// The IANA zone this node reads a schedule's `Local` in. Not said by
    /// an older node, nor where the machine's zone has no name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_zone: Option<String>,
    pub scheduled_prompts: Vec<ListedPrompt>,
}

/// A listed prompt: its summary, or the prompt in full with `full`.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ListedPrompt {
    Full(Box<ScheduledPrompt>),
    Summary(Box<ScheduledSummary>),
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ScheduledSummary {
    pub id: String,
    pub name: String,
    pub sessions: Vec<String>,
    pub schedule: Schedule,
    pub paused: bool,
    /// Why the node is holding the prompt, or an empty string.
    pub held: String,
    /// When its next send goes: at the time it was moved to where that
    /// send is changed, and the one after where it is skipped.
    pub next_send: Option<Timestamp>,
    pub last_status: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ScheduledPromptResult {
    #[schemars(with = "String")]
    pub node: NodeId,
    pub scheduled_prompt: ScheduledPrompt,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ScheduledSent {
    pub scheduled_prompt: ScheduledPrompt,
    pub send: SendEntry,
    #[schemars(with = "String")]
    pub node: NodeId,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ScheduledDeleted {
    pub deleted: String,
    #[schemars(with = "String")]
    pub node: NodeId,
}

ahjo_core::typed_commands! {
    names NAMES;
    ScheduledList => "scheduled_list", ScheduledListed;
    ScheduledShow => "scheduled_show", ScheduledPromptResult;
    ScheduledCreate => "scheduled_create", ScheduledPromptResult;
    ScheduledEdit => "scheduled_edit", ScheduledPromptResult;
    ScheduledCopy => "scheduled_copy", ScheduledPromptResult;
    ScheduledPause => "scheduled_pause", ScheduledPromptResult;
    ScheduledResume => "scheduled_resume", ScheduledPromptResult;
    ScheduledSend => "scheduled_send", ScheduledSent;
    ScheduledDelete => "scheduled_delete", ScheduledDeleted;
    ScheduledCapabilities => "scheduled_list_capabilities", ScheduledCapable;
    ScheduledMoveSend => "scheduled_move_send", ScheduledPromptResult;
    ScheduledShowSession => "scheduled_show_session", ScheduledSessionShown;
}
